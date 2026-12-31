//! Code generation: a spec becomes plain Rust with no macros beyond the built-in derives.
//! One module per script, one crate per shard (a folder under `scripts/`), one `main.rs` for
//! the app.
//!
//! A script's module has two parts. `sealed` holds everything generated. `body` holds the
//! script's `body.rs` and nothing else. It is a sibling of `sealed`, so nothing private in
//! there is visible to it, and it is compiled without a prelude, so the only names that exist
//! in it are the ones imported at its top: the script's own types, `kumi_rt::script`, and a
//! fixed list from the standard library. Generated code never looks a name up in the body's
//! module except `run`, so whatever a body defines, it defines for itself.
use crate::diag::Diags;
use crate::plan::{self, DbWant, Expect, OutCheck, SessionWant};
use crate::spec::*;
use crate::tmpl::{self, Scope, TTy};
use std::fmt::Write;
use toml::Value;

fn lit(s: &str) -> String {
    format!("{s:?}")
}

/// Several texts, as the items of an array.
fn lits(all: &[String]) -> String {
    all.iter().map(|s| lit(s)).collect::<Vec<_>>().join(", ")
}

pub(crate) fn row_name(q: &str) -> String {
    format!("{}Row", camel(q))
}

/// The first row-returning query in `s` with the exact same columns (names, types, nullability)
/// as `q`. When two queries in one script select the same columns, the later row type is a type
/// alias for the first so `body.rs` can return either from an `if`/`match` without converting.
pub(crate) fn canonical_row_query<'a>(s: &'a Spec, q: &'a Query) -> &'a Query {
    if q.cols.is_empty() {
        return q;
    }
    s.queries
        .iter()
        .find(|o| {
            matches!(o.returns, Returns::One | Returns::OneOpt | Returns::Many)
                && (o.row_type.is_none() && q.row_type.is_none() || o.rust_row() == q.rust_row())
                && o.cols == q.cols
        })
        .unwrap_or(q)
}

fn output_row_name(s: &Spec, name: &str) -> String {
    s.queries.iter().find(|q| q.name == name).map_or_else(|| row_name(name), Query::rust_row)
}

pub(crate) fn canonical_row_name(s: &Spec, q: &str) -> String {
    match s.queries.iter().find(|x| x.name == q) {
        Some(query) => canonical_row_query(s, query).rust_row(),
        None => row_name(q),
    }
}

fn cols_of<'a>(s: &'a Spec, q: &str) -> &'a [Col] {
    s.queries.iter().find(|x| x.name == q).map(|x| x.cols.as_slice()).unwrap_or(&[])
}

/// Write one value of a scalar field into the JSON string `s`. `e` is a place expression.
fn emit_type_def(w: &mut String, t: &crate::spec::TypeDef, indent: &str) {
    let name = &t.name;
    let _ = writeln!(
        w,
        "{indent}/// A value of type `{name}` (`[types.{name}]`).\n{indent}#[derive(Debug, Clone, PartialEq, Default)]\n{indent}pub struct {name} {{"
    );
    for f in &t.fields {
        let _ = writeln!(w, "{indent}    pub {}: {},", f.name, f.rust());
    }
    let _ = writeln!(w, "{indent}}}\n\n{indent}impl {name} {{");
    let _ = writeln!(
        w,
        "{indent}    /// From a value that was held to this type's shape (`nested::read`).\n{indent}    #[allow(dead_code)]\n{indent}    pub fn from_val(v: &::kumi_rt::nested::Val) -> {name} {{\n{indent}        {name} {{"
    );
    for f in &t.fields {
        let _ = writeln!(w, "{indent}            {}: {},", f.name, from_val(f, &format!("v.get({})", lit(f.wire_name()))));
    }
    let _ = writeln!(
        w,
        "{indent}        }}\n{indent}    }}\n{indent}    /// As the value the runtime holds to this type's rules (`nested::holds`).\n{indent}    #[allow(dead_code)]\n{indent}    pub fn to_val(&self) -> ::kumi_rt::nested::Val {{\n{indent}        ::kumi_rt::nested::Val::Obj(::std::vec!["
    );
    for f in &t.fields {
        let _ = writeln!(w, "{indent}            (::std::string::String::from({}), {}),", lit(f.wire_name()), to_val(f, &format!("self.{}", f.name)));
    }
    let _ = writeln!(
        w,
        "{indent}        ])\n{indent}    }}\n{indent}    #[allow(dead_code)]\n{indent}    pub fn json(&self, s: &mut String) {{\n{indent}        s.push('{{');"
    );
    for (i, f) in t.fields.iter().enumerate() {
        let _ = writeln!(w, "{indent}        s.push_str({});", lit(&format!("{}\"{}\":", if i > 0 { "," } else { "" }, f.wire_name())));
        let e = format!("self.{}", f.name);
        let line = match (f.list, f.ty) {
            (true, Ty::Nested) => {
                format!("s.push('['); for (i, v) in {e}.iter().enumerate() {{ if i > 0 {{ s.push(','); }} v.json(s); }} s.push(']');")
            }
            (true, item) => json_list(item, &format!("&{e}")),
            (false, ty) => json_scalar(ty, f.optional, &e),
        };
        let _ = writeln!(w, "{indent}        {line}");
    }
    let _ = writeln!(
        w,
        "{indent}        s.push('}}');\n{indent}    }}\n{indent}    #[allow(dead_code)]\n{indent}    pub fn json_omit_none(&self, s: &mut String) {{\n{indent}        s.push('{{');\n{indent}        let mut first = true;"
    );
    for f in &t.fields {
        let e = format!("self.{}", f.name);
        let key = lit(&format!("\"{}\":", f.wire_name()));
        if f.optional && !f.list {
            let v_expr = if matches!(f.ty, Ty::Int | Ty::Float | Ty::Bool) { "*v" } else { "v" };
            let inner = if f.ty == Ty::Nested { "v.json_omit_none(s);".to_string() } else { json_scalar(f.ty, false, v_expr) };
            let _ = writeln!(
                w,
                "{indent}        if let Some(ref v) = {e} {{\n{indent}            if !first {{ s.push(','); }} first = false;\n{indent}            s.push_str({key});\n{indent}            {inner}\n{indent}        }}"
            );
        } else {
            let line = match (f.list, f.ty) {
                (true, Ty::Nested) => {
                    format!("s.push('['); for (i, v) in {e}.iter().enumerate() {{ if i > 0 {{ s.push(','); }} v.json_omit_none(s); }} s.push(']');")
                }
                (true, item) => json_list(item, &format!("&{e}")),
                (false, Ty::Nested) => format!("{e}.json_omit_none(s);"),
                (false, ty) => json_scalar(ty, false, &e),
            };
            let _ = writeln!(w, "{indent}        if !first {{ s.push(','); }} first = false;\n{indent}        s.push_str({key});\n{indent}        {line}");
        }
    }
    let _ = writeln!(w, "{indent}        let _ = first;\n{indent}        s.push('}}');\n{indent}    }}\n{indent}}}\n");
}

fn json_scalar(ty: Ty, opt: bool, e: &str) -> String {
    match (ty, opt) {
        (Ty::Int, false) => format!("::kumi_rt::json::int_into(s, {e});"),
        (Ty::Float, false) => format!("::kumi_rt::json::float_into(s, {e});"),
        (Ty::Text | Ty::Uuid, false) => format!("::kumi_rt::json::str_into(s, &{e});"),
        (Ty::Json, false) => format!("::kumi_rt::json::raw_into(s, &{e});"),
        (Ty::Bool, false) => format!("s.push_str(if {e} {{ \"true\" }} else {{ \"false\" }});"),
        (Ty::Int, true) => format!("::kumi_rt::json::opt_int_into(s, &{e});"),
        (Ty::Float, true) => format!("::kumi_rt::json::opt_float_into(s, &{e});"),
        (Ty::Text | Ty::Uuid, true) => format!("::kumi_rt::json::opt_str_into(s, &{e});"),
        (Ty::Json, true) => format!("::kumi_rt::json::opt_raw_into(s, &{e});"),
        (Ty::Bool, true) => format!("::kumi_rt::json::opt_bool_into(s, &{e});"),
        (Ty::Date | Ty::DateTime, false) => format!("::kumi_rt::time::json_into(s, &{e});"),
        (Ty::Date | Ty::DateTime, true) => format!("::kumi_rt::time::opt_json_into(s, &{e});"),
        // A file is an input of an action and nothing else (E062): never written as JSON.
        (Ty::File, _) => format!("let _ = &{e};"),
        // A value of a declared type writes itself (`json` of its struct).
        (Ty::Nested, false) => format!("{e}.json(s);"),
        (Ty::Nested, true) => format!("match &{e} {{ Some(v) => v.json(s), None => s.push_str(\"null\") }}"),
    }
}

/// Recursive template type of a declared `[types.<Name>]` object (depth-bounded at 6 levels),
/// preserving nested lists and nested objects so `view.html` can loop `{% for opt in q.options %}`.
pub(crate) fn obj_tty(s: &Spec, ty: &str, depth: usize) -> Vec<(String, tmpl::TTy)> {
    if depth == 0 {
        return Vec::new();
    }
    let fields = s.types.iter().find(|t| t.name == ty).map(|t| t.fields.as_slice()).unwrap_or_default();
    fields
        .iter()
        .filter_map(|f| {
            let tty = match (f.ty, f.list, f.optional) {
                (Ty::Nested, true, _) => {
                    let inner = f.obj.as_deref()?;
                    tmpl::TTy::Objects(obj_tty(s, inner, depth - 1))
                }
                (Ty::Nested, false, false) => {
                    let inner = f.obj.as_deref()?;
                    tmpl::TTy::Object(obj_tty(s, inner, depth - 1))
                }
                (Ty::Nested, false, true) => {
                    let inner = f.obj.as_deref()?;
                    tmpl::TTy::OptObject(obj_tty(s, inner, depth - 1))
                }
                (t, true, _) => tmpl::TTy::List(t),
                (t, false, opt) => tmpl::TTy::Scalar(t, opt),
            };
            Some((f.name.clone(), tty))
        })
        .collect()
}

/// A `nested::Shape` written out as the Rust expression that builds it.
pub(crate) fn shape_expr(shape: &kumi_rt::nested::Shape) -> String {
    use kumi_rt::nested::Shape;
    let opt = |n: &Option<i64>| n.map_or("None".to_string(), |n| format!("Some({n}i64)"));
    let opt_f = |n: &Option<f64>| n.map_or("None".to_string(), |n| format!("Some({n:?}_f64)"));
    match shape {
        Shape::Int { min, max } => format!("::kumi_rt::nested::Shape::Int {{ min: {}, max: {} }}", opt(min), opt(max)),
        Shape::Float { min, max } => format!("::kumi_rt::nested::Shape::Float {{ min: {}, max: {} }}", opt_f(min), opt_f(max)),
        Shape::Text { min, max, one_of, trim } => format!(
            "::kumi_rt::nested::Shape::Text {{ min: {}, max: {}, one_of: ::std::vec![{}], trim: {trim} }}",
            opt(min),
            opt(max),
            one_of.iter().map(|o| format!("::std::string::String::from({})", lit(o))).collect::<Vec<_>>().join(", ")
        ),
        Shape::Bool => "::kumi_rt::nested::Shape::Bool".to_string(),
        Shape::Date => "::kumi_rt::nested::Shape::Date".to_string(),
        Shape::DateTime => "::kumi_rt::nested::Shape::DateTime".to_string(),
        Shape::Uuid => "::kumi_rt::nested::Shape::Uuid".to_string(),
        Shape::Json => "::kumi_rt::nested::Shape::Json".to_string(),
        Shape::Obj(members) => format!(
            "::kumi_rt::nested::Shape::Obj(::std::vec![{}])",
            members
                .iter()
                .map(|m| format!("::kumi_rt::nested::Member::new({}, {}, {})", lit(&m.name), shape_expr(&m.shape), m.optional))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Shape::List { item, min_items, max_items } => {
            format!(
                "::kumi_rt::nested::Shape::List {{ item: ::std::boxed::Box::new({}), min_items: {min_items}i64, max_items: {max_items}i64 }}",
                shape_expr(item)
            )
        }
    }
}

/// The expression that makes a `nested::Val` of the field `e` of a declared type's struct
/// (or of `Input`): the inverse of `from_val`.
fn to_val(f: &Field, e: &str) -> String {
    let one = |e: &str| match f.ty {
        Ty::Int => format!("::kumi_rt::nested::Val::Int(*{e})"),
        Ty::Float => format!("::kumi_rt::nested::Val::Float(*{e})"),
        Ty::Text | Ty::File => format!("::kumi_rt::nested::Val::Text(::std::clone::Clone::clone({e}))"),
        Ty::Uuid => format!("::kumi_rt::nested::Val::Uuid(::std::clone::Clone::clone({e}))"),
        Ty::Json => format!("::kumi_rt::nested::Val::Json(::std::clone::Clone::clone({e}))"),
        Ty::Bool => format!("::kumi_rt::nested::Val::Bool(*{e})"),
        Ty::Date => format!("::kumi_rt::nested::Val::Date(*{e})"),
        Ty::DateTime => format!("::kumi_rt::nested::Val::DateTime(*{e})"),
        Ty::Nested => format!("{e}.to_val()"),
    };
    if f.list {
        format!("::kumi_rt::nested::Val::List({e}.iter().map(|v| {}).collect())", one("v"))
    } else if f.optional {
        format!("match &{e} {{ Some(v) => {}, None => ::kumi_rt::nested::Val::Null }}", one("v"))
    } else {
        one(&format!("(&{e})"))
    }
}

/// The name of the generated function that gives a nested input field's shape.
fn shape_fn(field: &str) -> String {
    format!("shape_of_{field}")
}

/// The expression that makes a field of a declared type's struct out of `v`, a `&Val`.
fn from_val(f: &Field, v: &str) -> String {
    let one = |v: &str| match f.ty {
        Ty::Int => format!("{v}.int()"),
        Ty::Float => format!("{v}.float()"),
        Ty::Text | Ty::File => format!("{v}.text()"),
        Ty::Uuid => format!("{v}.uuid()"),
        Ty::Json => format!("{v}.json()"),
        Ty::Bool => format!("{v}.bool()"),
        Ty::Date => format!("{v}.date()"),
        Ty::DateTime => format!("{v}.datetime()"),
        Ty::Nested => format!("{}::from_val({v})", f.obj.as_deref().unwrap_or("Input")),
    };
    if f.list {
        format!("{v}.items().iter().map(|v| {}).collect()", one("v"))
    } else if f.optional {
        format!("{v}.opt().map(|v| {})", one("v"))
    } else {
        one(v)
    }
}

/// Write a list of plain values into the JSON string `s`. `e` is a slice expression.
fn json_list(item: Ty, e: &str) -> String {
    format!("::kumi_rt::json::{}_into(s, {e});", if item == Ty::Int { "ints" } else { "strs" })
}

/// The Rust type of a query's argument: a slice for a list, text borrowed.
fn query_arg(q: &Query, name: &str, ty: Ty, opt: bool) -> String {
    if q.lists.contains(name) { list_rust_arg(ty) } else { ty.rust_arg(opt) }
}

/// The statement that counts the rows of an example's `db` check with `rows`.
pub fn rows_of(sql: &str) -> String {
    format!("SELECT COUNT(*) FROM ({}) AS kumi_rows", sql.trim().trim_end_matches(';'))
}

/// The built-in `Forbidden`: in every script that has a caller, unless the spec declares its
/// own `forbidden` (which may then carry a sentence of its own).
pub(crate) fn has_forbidden_auto(s: &Spec) -> bool {
    s.kind != Kind::Job && !s.errors.iter().any(|(n, _)| n == "forbidden")
}

/// The built-in `Unauthorized`: in every script that has a caller, unless the spec declares
/// its own `unauthorized` (with a custom message, dynamic detail, or raw JSON body).
pub(crate) fn has_unauthorized(s: &Spec) -> bool {
    s.kind != Kind::Job && !s.errors.iter().any(|(n, _)| n == "unauthorized")
}

/// The built-in `Redirect(String)`: in every HTML page and action, allowing a body to
/// conditionally redirect a browser with 303 (`Err(Error::Redirect("/target".into()))`).
pub(crate) fn has_redirect_err(s: &Spec) -> bool {
    s.kind != Kind::Job && s.file_out.is_none() && s.redirect.is_none()
}

pub(crate) fn needs_actor(s: &Spec) -> bool {
    s.kind != Kind::Job && s.actor != ActorRule::Public
}

/// The tag for the app's built stylesheet, on the pages that may load one.
pub(crate) fn css_link(app: &App, s: &Spec) -> Option<String> {
    app.ui_css_href.as_deref().filter(|_| !s.sandbox).map(|href| format!("<link rel=\"stylesheet\" href=\"{href}\">"))
}

/// True when a page's view, its layout, or an included partial uses interactive UI or native attributes
/// (`data-action`, `data-state`, `data-sync-url`, `data-on:*`, `data-native-*`) so `/_kumi/ui.js` is injected.
/// Plain pages pay zero bytes.
pub(crate) fn uses_ui(app: &App, s: &Spec) -> bool {
    // A sandboxed page loads nothing from the app: the browser would refuse the script.
    if s.sandbox {
        return false;
    }
    if app.ui_nav || app.specs.iter().any(|a| a.form.as_deref() == Some(s.id.as_str()) && a.form_anchor.is_some()) {
        return true;
    }
    const MARKERS: [&str; 5] = ["data-action=", "data-sync-url=", "data-on:", "data-native-", "data-nav"];
    let has_json_state = |html: &str| {
        let mut rest = html;
        while let Some(at) = rest.find("data-state=") {
            rest = &rest[at + "data-state=".len()..];
            let t = rest.trim_start();
            let inner = t.strip_prefix('\'').or_else(|| t.strip_prefix('"')).unwrap_or(t).trim_start();
            if inner.starts_with('{') && !inner.starts_with("{%") {
                return true;
            }
        }
        false
    };
    let has = |html: &str| MARKERS.iter().any(|m| html.contains(m)) || has_json_state(html);
    let mut visited = std::collections::BTreeSet::new();
    let mut stack: Vec<&str> = Vec::new();
    if let Some(v) = s.view.as_deref() {
        stack.push(v);
    }
    if let Some(l) = s.layout.as_deref()
        && let Some(src) = app.layouts.get(l)
    {
        stack.push(src.as_str());
    }
    while let Some(src) = stack.pop() {
        if has(src) {
            return true;
        }
        let mut rest = src;
        while let Some(at) = rest.find("{% include") {
            rest = &rest[at + 10..];
            let Some(q1) = rest.find('"') else { break };
            let after = &rest[q1 + 1..];
            let Some(q2) = after.find('"') else { break };
            let name = &after[..q2];
            if visited.insert(name)
                && let Some(p) = app.partials.get(name)
            {
                stack.push(p.as_str());
            }
            rest = &after[q2 + 1..];
        }
    }
    false
}

/// True for a live page that shows every caller the same: one render then serves all its
/// watchers with the same role and input, instead of one render each.
///
/// The caller can reach what a page shows in two places, and both must be free of it:
///
/// - **`body.rs`.** The view prints the body's output, queries get their arguments from it,
///   and its module can name nothing but its own generated types: the caller reaches it only
///   as `cx.actor`, and the key they called with as `cx.api_key`. So a body in which neither
///   word (`actor`, `api_key`) occurs cannot read who is calling. (A comment that has the
///   word counts too: the page is then rendered per caller, which is slower and never wrong.)
/// - **The layout.** A layout may show who is signed in (`{% if actor %}{{ actor.id }}`),
///   itself or through a partial it includes (`layout_shows_actor`). Such a page differs
///   between two callers of the same role by the id alone, so it is never shared.
///
/// A page that watches a key by `actor.id` is per caller by its own spec. Nothing else of a
/// request reaches a live render: it is the page's `GET` with no body, so no form is shown
/// again in it (`FormState::none()`).
///
/// Who may open the page is not affected: every caller is checked when their stream opens,
/// and a shared render runs as one of the watchers it is for, who all have the same role.
pub fn shared_live(app: &App, s: &Spec) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let names = |what: &str| s.body.match_indices(what).any(|(at, _)| !s.body[..at].ends_with(word) && !s.body[at + what.len()..].starts_with(word));
    s.live
        && !s.request_meta
        && !names("actor")
        && !names("api_key")
        && !s.watch.iter().any(|w| matches!(w.key, Some((_, WatchKey::ActorId | WatchKey::ActorSub))))
        && !layout_shows_actor(app, s)
}

/// True when a script runs on SQLite, never writes anything or makes outbound HTTP calls,
/// and is statically guaranteed to execute at most one read-only SQL statement (zero queries
/// at all, or one query called at most once outside any loop). Such a call needs neither
/// `BEGIN` nor `COMMIT`: zero queries never touch the database, and a single SQLite `SELECT`
/// is already an atomic snapshot in WAL mode.
pub(crate) fn needs_no_tx(s: &Spec, app: &App) -> bool {
    if writes_anything(s) || late_begin(s) {
        return false;
    }
    if s.queries.is_empty() {
        return true;
    }
    if app.database == Database::Sqlite && s.queries.len() == 1 {
        let body = s.body.as_str();
        let has_loop = body.contains("for ") || body.contains("while ") || body.contains("loop ") || body.contains("loop{");
        let single_fn = body.matches("fn ").count() <= 1;
        let single_db_call = body.matches("cx.db.").count() <= 1;
        return !has_loop && single_fn && single_db_call;
    }
    false
}

/// A script whose transaction opens at its first statement instead of before the body runs:
/// one that may do slow work that needs no database first (hashing a password takes tens of
/// milliseconds). On SQLite a write transaction holds the one writer's place from the
/// moment it opens, so such a body does the slow work first and its queries after.
pub(crate) fn late_begin(s: &Spec) -> bool {
    s.password || !s.http.is_empty()
}

pub(crate) fn writes_anything(s: &Spec) -> bool {
    s.kind == Kind::Job || !s.writes.is_empty() || s.mail || !s.jobs.is_empty() || s.http_later || ends_a_users_sessions(s) || s.files
}

/// Whether the script ends a user's sessions: it has `[effects] session = true` and its
/// body holds the word `end_all`. What it ends is a row of a system table, written with the
/// call, so its transaction is one that writes. (A comment with the word in it counts too:
/// the script then takes a writer's turn it does not need, which is slower and never wrong.)
pub(crate) fn ends_a_users_sessions(s: &Spec) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let has = |needle: &str| s.body.match_indices(needle).any(|(at, _)| !s.body[..at].ends_with(word) && !s.body[at + needle.len()..].starts_with(word));
    s.session && (has("end_all") || has("end_all_sub"))
}

/// Split a layout into the HTML before and after the page content. A fixed title is put in
/// here. A title that depends on the output (it holds a tag) is known only when the page
/// renders: its `{{ title }}` marks stay, for `push_shell` to fill in.
pub(crate) fn layout_parts(app: &App, s: &Spec) -> (String, String) {
    let Some(src) = s.layout.as_ref().and_then(|l| app.layouts.get(l)) else { return (String::new(), String::new()) };
    let src = if tmpl::has_tags(&s.title) {
        src.clone()
    } else {
        let mut title = String::new();
        kumi_rt::fmt::esc(&mut title, &s.title);
        src.replace(TITLE_MARK, &title)
    };
    match src.split_once("{{ content }}") {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (src, String::new()),
    }
}

pub(crate) fn words_script(words: &std::collections::BTreeMap<String, String>) -> String {
    if words.is_empty() {
        return String::new();
    }
    let mut json = String::from("{");
    for (i, (k, v)) in words.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        kumi_rt::json::str_into(&mut json, k);
        json.push(':');
        kumi_rt::json::str_into(&mut json, v);
    }
    json.push('}');
    let safe = crate::islands::escape_json_for_script(&json);
    format!("<script type=\"application/json\" id=\"kumi-words\">{safe}</script>")
}

/// Inject a `<link>` tag into `<head>` right before `</head>` (AFTER the layout's own
/// `<link>`/`<style>` tags). Because built-in preflight is wrapped in `@layer base`, unlayered
/// app stylesheets always win over preflight while unlayered utility classes (`hidden`, `sm:*`)
/// win over component classes (`.btn`). Falls back to the start of the document if no `</head>`.
pub(crate) fn inject_head(html: &str, tag: &str) -> String {
    // `to_ascii_lowercase` preserves byte offsets 1:1 for all UTF-8 strings.
    let lower = html.to_ascii_lowercase();
    if let Some(head_end) = lower.find("</head>") { format!("{}{tag}{}", &html[..head_end], &html[head_end..]) } else { format!("{tag}{html}") }
}

/// A page's layout when it is a template of its own (it holds a tag besides `{{ title }}` and
/// `{{ content }}`), as source.
pub(crate) fn layout_template<'a>(app: &'a App, s: &Spec) -> Option<&'a String> {
    s.layout.as_ref().and_then(|l| app.layouts.get(l)).filter(|src| !tmpl::plain_layout(src))
}

/// True when what a caller is shown of this page depends on who they are through its layout:
/// the layout (or a partial it includes) reads `actor`. The render of such a page is not the
/// same for two callers even when the script's output is, so it must never be shared between
/// them. The generated module says the same as `SHOWS_ACTOR`.
pub fn layout_shows_actor(app: &App, s: &Spec) -> bool {
    layout_template(app, s).is_some_and(|src| tmpl::compile_layout(src, &app.partials, &mut String::new(), 0).unwrap_or(false))
}

/// A value of an example's input as JSON.
pub(crate) fn json_value(out: &mut String, v: &toml::Value) {
    match v {
        Value::String(x) => kumi_rt::json::str_into(out, x),
        Value::Integer(n) => out.push_str(&n.to_string()),
        Value::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Float(f) if f.is_finite() => kumi_rt::json::float_into(out, *f),
        // JSON has no infinity: as text it is refused where a number is asked for, as it should be.
        Value::Float(f) => kumi_rt::json::str_into(out, &f.to_string()),
        Value::Datetime(d) => kumi_rt::json::str_into(out, &d.to_string()),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_value(out, item);
            }
            out.push(']');
        }
        // A nested value: an inline table, as an example writes an object.
        Value::Table(fields) => {
            out.push('{');
            for (i, (k, item)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                kumi_rt::json::str_into(out, k);
                out.push(':');
                json_value(out, item);
            }
            out.push('}');
        }
    }
}

/// A value of an example's input as a form would send it.
pub(crate) fn typed_text(v: &toml::Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Integer(n) => n.to_string(),
        Value::Float(f) => format!("{f:?}"),
        Value::Boolean(b) => b.to_string(),
        Value::Datetime(d) => d.to_string(),
        Value::Array(items) => items.iter().map(typed_text).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    }
}

/// The fields of the forms a page holds: the input fields of every action that names the page
/// as its `form`, each once, in the order met. `None` for a page no action names.
pub(crate) fn form_fields(app: &App, page: &Spec) -> Option<Vec<String>> {
    let mut fields: Vec<String> = Vec::new();
    let mut any = false;
    for a in app.specs.iter().filter(|a| a.kind == Kind::Action && a.form.as_deref() == Some(page.id.as_str())) {
        any = true;
        for f in &a.input {
            if !fields.contains(&f.name) {
                fields.push(f.name.clone());
            }
        }
        // The places inside a nested field, as a form names them, with the number of a
        // list's item left out: `lines[]`, `lines[].sku`, `ship_to.zip`.
        for f in a.input.iter().filter(|f| f.ty == Ty::Nested) {
            let mut places = Vec::new();
            form_places(a, f, f.name.clone(), &mut places);
            for place in places {
                if !fields.contains(&place) {
                    fields.push(place);
                }
            }
        }
    }
    any.then_some(fields)
}

fn form_places(s: &Spec, f: &Field, at: String, out: &mut Vec<String>) {
    let at = if f.list {
        out.push(format!("{at}[]"));
        format!("{at}[]")
    } else {
        at
    };
    let Some(t) = s.types.iter().find(|t| Some(&t.name) == f.obj.as_ref()) else { return };
    for m in &t.fields {
        let place = format!("{at}.{}", m.name);
        out.push(place.clone());
        // Three objects deep at most (E073): this ends.
        if m.ty == Ty::Nested && out.len() < 10_000 {
            form_places(s, m, place, out);
        }
    }
}

/// The page that holds an action's form, when the spec names one that exists.
pub(crate) fn form_page<'a>(app: &'a App, s: &Spec) -> Option<&'a Spec> {
    let id = s.form.as_ref().filter(|_| s.kind == Kind::Action)?;
    app.specs.iter().find(|p| &p.id == id && p.kind == Kind::Page && p.shard == s.shard)
}

/// How a page is rendered by its own handler and by its examples: `render(&o)`, or
/// `render_with` when the page's layout is a template or the page holds a form. `caller` is
/// an expression for the `Option<&Actor>` to show the page to.
/// `render_call` as a kind, for a script's test plan.
pub(crate) fn page_render(app: &App, s: &Spec) -> plan::Render {
    match (layout_template(app, s).is_some(), form_fields(app, s).is_some()) {
        (false, false) => plan::Render::Plain,
        (true, _) => plan::Render::ForCaller,
        (false, true) => plan::Render::WithForm,
    }
}

/// The normalized route pattern of `s` (`"/"`, `"/invoices/:id"`).
pub fn route_path_str(s: &Spec) -> String {
    if s.path.is_empty() {
        return "/".to_string();
    }
    let mut out = String::new();
    for seg in &s.path {
        out.push('/');
        match seg {
            Seg::Lit(l) => out.push_str(l),
            Seg::Param(p) => {
                out.push(':');
                out.push_str(p);
            }
        }
    }
    out
}

fn render_call(app: &App, s: &Spec, o: &str, caller: &str) -> String {
    match (layout_template(app, s).is_some(), form_fields(app, s).is_some()) {
        (false, false) => format!("render({o})"),
        (true, _) => format!("render_at({o}, {caller}, ::kumi_rt::http::FormState::none(), &req.path, &req.query)"),
        (false, true) => format!("render_with({o}, None, ::kumi_rt::http::FormState::none())"),
    }
}

/// Where a layout wants the page's title.
pub(crate) const TITLE_MARK: &str = "{{ title }}";

/// Append one half of the layout in `render`. With `title` set, the half still holds its
/// `{{ title }}` marks, and each becomes the string `render` computed from the output.
fn push_shell(w: &mut String, half: &str, title: bool) {
    if !title {
        let _ = writeln!(w, "        s.push_str({});", lit(half));
        return;
    }
    for (i, part) in half.split(TITLE_MARK).enumerate() {
        if i > 0 {
            let _ = writeln!(w, "        s.push_str(&title);");
        }
        if !part.is_empty() {
            let _ = writeln!(w, "        s.push_str({});", lit(part));
        }
    }
}

/// The types a body's module imports by name. Everything else a body can name comes through
/// one glob import of `kumi_rt::script`. The split is about the compiler's messages and its
/// speed: it prints `Vec<String>` instead of `std::vec::Vec<std::string::String>` only for a
/// name imported by name where it is used, and every such import in every body costs
/// compile time (about 50 µs each).
const BODY_STD: &str = "        use ::kumi_rt::script::{HashMap, HashSet};
        use ::std::collections::{BTreeMap, BTreeSet};
        use ::std::prelude::rust_2024::{Err, None, Ok, Option, Result, Some, String, Vec};";

/// Macros the compiler finds in every module, with or without a prelude. `kumi_rt::script`
/// has a macro of the same name for each, which refuses to expand. The glob import of that
/// module already makes a call to one an error (the name is then ambiguous); importing these
/// by name as well takes the built-in ones away outright. They are the ones that read files
/// and the environment at build time and tell a test build from a release build. The list is
/// short because every name imported into every body costs compile time.
const BODY_BLOCKED: &str = "cfg, env, include, include_bytes, include_str, option_env";

pub fn script_module_with(app: &App, s: &Spec, include_tests: bool, dynamic_bounds: bool, d: &mut Diags) -> (String, Vec<String>) {
    script_module_inner(app, s, include_tests, dynamic_bounds, include_tests, d)
}

fn script_module_inner(app: &App, s: &Spec, include_tests: bool, dynamic_bounds: bool, test_api: bool, d: &mut Diags) -> (String, Vec<String>) {
    let slim = !test_api;
    let is_form_target = s.kind == Kind::Page && form_fields(app, s).is_some();
    let has_helpers = !app.helpers.is_empty();
    let body_uses = |needles: &[&str]| {
        needles.iter().any(|n| s.body.contains(n)) || (has_helpers && app.helpers.iter().any(|(_, h)| needles.iter().any(|n| h.contains(n))))
    };
    let need_debug = !slim || body_uses(&[":?", ":#?", "dbg!", "Debug"]);
    let need_clone = !slim || body_uses(&["clone", "Clone"]);
    let need_eq = !slim || body_uses(&["==", "!=", "PartialEq", "contains", "dedup", "position", "assert_eq", "assert_ne"]);
    let no_tx = needs_no_tx(s, app);
    let retries = app.database == Database::Postgres && !no_tx;
    let login = app.login.as_deref().filter(|_| needs_actor(s));
    let derive_line = |dbg: bool, cln: bool, eq: bool| -> String {
        let mut traits = Vec::new();
        if dbg {
            traits.push("Debug");
        }
        if cln {
            traits.push("Clone");
        }
        if eq {
            traits.push("PartialEq");
        }
        if traits.is_empty() { String::new() } else { format!("    #[derive({})]\n", traits.join(", ")) }
    };
    let mut o = String::new();
    let w = &mut o;
    let _ = writeln!(w, "/// Generated from {}. Do not edit: change spec.toml or body.rs.", s.file);
    let _ = writeln!(w, "pub mod {} {{", s.name);
    let _ = writeln!(w, "    /// Everything generated. body.rs is compiled in `body`, next to this module, and cannot see into it.");
    let _ = writeln!(w, "    mod sealed {{");
    let _ = writeln!(w, "    use ::kumi_rt::prelude::*;");
    let _ = writeln!(w, "    use ::kumi_rt::server::Handled;\n");
    let _ = writeln!(w, "    pub const SCRIPT: &str = {};\n", lit(&s.id));
    if let Some(f) = &s.file_out {
        let _ = writeln!(
            w,
            "    /// What [output] file says the answer may be.\n    pub const ANSWERS: ::kumi_rt::files::Answers = ::kumi_rt::files::Answers {{ types: &[{}], max_bytes: {} }};\n",
            f.types.iter().map(|t| lit(t)).collect::<Vec<_>>().join(", "),
            f.max_bytes
        );
    }

    // Input, Output
    let _ = writeln!(w, "{}    pub struct Input {{", derive_line(need_debug, need_clone || retries || redirect_uses_input(s), need_eq));
    for f in &s.input {
        let _ = writeln!(w, "        pub {}: {},", f.name, f.rust());
    }
    let _ = writeln!(w, "    }}\n");
    let _ = writeln!(w, "{}    pub struct Output {{", derive_line(need_debug, need_clone, need_eq));
    for f in &s.output {
        let t = match &f.ty {
            OutTy::Scalar(ty, opt) => ty.rust(*opt),
            OutTy::Row(q) => output_row_name(s, q),
            OutTy::OptRow(q) => format!("Option<{}>", output_row_name(s, q)),
            OutTy::Rows(q) => format!("Vec<{}>", output_row_name(s, q)),
            OutTy::List(item) => list_rust(*item),
            OutTy::Obj(name, false) => name.clone(),
            OutTy::Obj(name, true) => format!("Option<{name}>"),
            OutTy::Objs(name) => format!("Vec<{name}>"),
        };
        let _ = writeln!(w, "        pub {}: {t},", f.name);
    }
    if s.file_out.is_some() {
        let _ = writeln!(
            w,
            "        /// The file this script answers: `FileAnswer::text`, `bytes`, `csv` or `kept`.\n        pub file: ::kumi_rt::files::FileAnswer,"
        );
    }
    let _ = writeln!(w, "    }}\n");

    // Error
    let has_payload = |n: &str| !matches!(s.error_payloads.get(n).copied().unwrap_or(crate::spec::ErrorPayload::Static), crate::spec::ErrorPayload::Static);
    let is_json_err = |n: &str| matches!(s.error_payloads.get(n), Some(crate::spec::ErrorPayload::Json));
    let any_json_err = s.errors.iter().any(|(n, _)| is_json_err(n));
    let _ = writeln!(w, "{}    pub enum Error {{", derive_line(need_debug, need_clone, need_eq || login.is_some()));
    for (n, _) in &s.errors {
        if has_payload(n) {
            let _ = writeln!(w, "        {}(String),", camel(n));
        } else {
            let _ = writeln!(w, "        {},", camel(n));
        }
    }
    if has_unauthorized(s) {
        let _ = writeln!(w, "        /// Nobody is signed in.\n        Unauthorized,");
    }
    if has_forbidden_auto(s) {
        let _ = writeln!(w, "        /// Signed in, but without the required role.\n        Forbidden,");
    }
    if has_redirect_err(s) {
        let _ = writeln!(w, "        /// Conditional 303 redirect to a safe relative path or https URL.\n        Redirect(String),");
    }
    let _ = writeln!(w, "        /// The input failed a rule from [input]. Holds `field: reason`.\n        Invalid(String),");
    let _ = writeln!(w, "        /// A query failed. `?` on a query result converts into this.\n        Db(DbError),\n    }}\n");
    let _ = writeln!(w, "    impl Error {{\n        pub fn code(&self) -> &'static str {{\n            match self {{");
    for (n, _) in &s.errors {
        let pat = if has_payload(n) { format!("Error::{}(_)", camel(n)) } else { format!("Error::{}", camel(n)) };
        let _ = writeln!(w, "                {pat} => {},", lit(n));
    }
    if has_unauthorized(s) {
        let _ = writeln!(w, "                Error::Unauthorized => \"unauthorized\",");
    }
    if has_forbidden_auto(s) {
        let _ = writeln!(w, "                Error::Forbidden => \"forbidden\",");
    }
    if has_redirect_err(s) {
        let _ = writeln!(w, "                Error::Redirect(_) => \"redirect\",");
    }
    let _ = writeln!(
        w,
        "                Error::Invalid(_) => \"invalid\",\n                Error::Db(d) if ::kumi_rt::run::is_busy(d) => \"busy\",\n                Error::Db(_) => \"internal\",\n            }}\n        }}"
    );
    let _ = writeln!(w, "        pub fn status(&self) -> u16 {{\n            match self {{");
    for (n, st) in &s.errors {
        let pat = if has_payload(n) { format!("Error::{}(_)", camel(n)) } else { format!("Error::{}", camel(n)) };
        let _ = writeln!(w, "                {pat} => {st},");
    }
    if has_unauthorized(s) {
        let _ = writeln!(w, "                Error::Unauthorized => 401,");
    }
    if has_forbidden_auto(s) {
        let _ = writeln!(w, "                Error::Forbidden => 403,");
    }
    if has_redirect_err(s) {
        let _ = writeln!(w, "                Error::Redirect(_) => 303,");
    }
    let _ = writeln!(
        w,
        "                Error::Invalid(_) => 422,\n                Error::Db(d) if ::kumi_rt::run::is_busy(d) => 503,\n                Error::Db(_) => 500,\n            }}\n        }}"
    );
    let mut detail_arms: Vec<String> = vec!["Error::Invalid(d)".to_string()];
    if has_redirect_err(s) {
        detail_arms.push("Error::Redirect(d)".to_string());
    }
    for (n, _) in &s.errors {
        if has_payload(n) {
            detail_arms.push(format!("Error::{}(d)", camel(n)));
        }
    }
    let _ = writeln!(
        w,
        "        pub fn detail(&self) -> Option<&str> {{\n            match self {{ {} => Some(d), _ => None }}\n        }}",
        detail_arms.join(" | ")
    );
    if any_json_err {
        let json_arms: Vec<String> = s.errors.iter().filter(|(n, _)| is_json_err(n)).map(|(n, _)| format!("Error::{}(_)", camel(n))).collect();
        let _ = writeln!(w, "        pub fn is_raw_json(&self) -> bool {{\n            matches!(self, {})\n        }}", json_arms.join(" | "));
    }
    let any_keep_jobs = s.errors.iter().any(|(n, _)| s.error_keep_jobs.contains(n));
    let _ = writeln!(w, "        pub fn retry_after(&self) -> Option<u32> {{\n            match self {{");
    for (n, _) in &s.errors {
        if let Some(&secs) = s.error_retry_after.get(n) {
            let pat = if has_payload(n) { format!("Error::{}(_)", camel(n)) } else { format!("Error::{}", camel(n)) };
            let _ = writeln!(w, "                {pat} => Some({secs}),");
        }
    }
    let _ = writeln!(w, "                _ if self.status() == 503 => Some(1),\n                _ => None,\n            }}\n        }}");
    if any_keep_jobs {
        let keep_arms: Vec<String> = s
            .errors
            .iter()
            .filter(|(n, _)| s.error_keep_jobs.contains(n))
            .map(|(n, _)| if has_payload(n) { format!("Error::{}(_)", camel(n)) } else { format!("Error::{}", camel(n)) })
            .collect();
        if !keep_arms.is_empty() {
            let _ = writeln!(w, "        pub fn keep_jobs(&self) -> bool {{\n            matches!(self, {})\n        }}", keep_arms.join(" | "));
        }
    }
    let _ = writeln!(
        w,
        "        /// The sentence a person is shown.\n{}        pub fn message(&self) -> String {{\n            match self {{",
        if slim { "        #[cold]\n        #[inline(never)]\n" } else { "" }
    );
    for (n, _) in &s.errors {
        if has_payload(n) {
            let _ = writeln!(w, "                Error::{}(d) => d.clone(),", camel(n));
        } else {
            let msg = s.error_msgs.get(n).cloned().unwrap_or_else(|| kumi_rt::http::humanize(n));
            let _ = writeln!(w, "                Error::{} => {}.to_string(),", camel(n), lit(&msg));
        }
    }
    if has_unauthorized(s) {
        let _ = writeln!(w, "                Error::Unauthorized => \"Sign in to continue.\".to_string(),");
    }
    if has_forbidden_auto(s) {
        let _ = writeln!(w, "                Error::Forbidden => \"You do not have access to this.\".to_string(),");
    }
    if has_redirect_err(s) {
        let _ = writeln!(w, "                Error::Redirect(_) => \"Redirecting.\".to_string(),");
    }
    let _ = writeln!(
        w,
        "                Error::Invalid(d) => ::kumi_rt::http::humanize(d),\n                Error::Db(d) if ::kumi_rt::run::is_busy(d) => \"Too many concurrent updates; please try again.\".to_string(),\n                Error::Db(_) => \"Something went wrong on our side.\".to_string(),\n            }}\n        }}\n    }}\n"
    );
    let _ = writeln!(w, "    impl From<DbError> for Error {{\n        fn from(e: DbError) -> Error {{\n            Error::Db(e)\n        }}\n    }}\n");

    // Declared types: shared types from `types.toml` are re-exported from `crate::types` unless
    // shadowed (directly or transitively) by a script-local `[types.<Name>]`.
    let mut local_only: std::collections::BTreeSet<&str> = s.types.iter().filter(|t| !t.shared).map(|t| t.name.as_str()).collect();
    loop {
        let before = local_only.len();
        for t in &s.types {
            if !local_only.contains(t.name.as_str()) && t.fields.iter().any(|f| f.obj.as_deref().is_some_and(|o| local_only.contains(o))) {
                local_only.insert(t.name.as_str());
            }
        }
        if local_only.len() == before {
            break;
        }
    }
    for t in &s.types {
        if t.shared && !local_only.contains(t.name.as_str()) {
            let _ = writeln!(w, "    #[allow(unused_imports)]\n    pub use ::{TYPES_CRATE}::types::{};\n", t.name);
        } else {
            emit_type_def(w, t, "    ");
        }
    }

    // Row types
    for q in &s.queries {
        if !matches!(q.returns, Returns::One | Returns::OneOpt | Returns::Many) {
            continue;
        }
        let rn = q.rust_row();
        let canon = canonical_row_query(s, q);
        if canon.name != q.name {
            let cn = canon.rust_row();
            if cn == rn {
                continue;
            }
            let _ = writeln!(w, "    /// Same columns as query `{}`.\n    pub type {rn} = {cn};\n", canon.name);
            continue;
        }
        let _ = writeln!(w, "    /// One row of query `{}`.\n{}    pub struct {rn} {{", q.name, derive_line(need_debug, need_clone, need_eq));
        for c in &q.cols {
            let _ = writeln!(w, "        pub {}: {},", c.name, c.ty.rust(c.nullable));
        }
        let _ = writeln!(w, "    }}\n");
        let cols_lit = q.cols.iter().map(|c| lit(&c.name)).collect::<Vec<_>>().join(", ");
        let _ = writeln!(
            w,
            "    impl {rn} {{\n        const COLS: &'static [&'static str] = &[{cols_lit}];\n        fn read(r: &mut ::kumi_rt::db::RowRef<'_>) -> Result<{rn}, DbError> {{\n            Ok({rn} {{"
        );
        for c in &q.cols {
            let m = match (c.ty, c.nullable) {
                (Ty::Int, false) => "int",
                (Ty::Float, false) => "float",
                (Ty::Text, false) => "text",
                (Ty::Uuid, false) => "uuid",
                (Ty::Json, false) => "json",
                (Ty::Bool, false) => "bool",
                (Ty::Date, false) => "date",
                (Ty::DateTime, false) => "datetime",
                (Ty::Int, true) => "opt_int",
                (Ty::Float, true) => "opt_float",
                (Ty::Text, true) => "opt_text",
                (Ty::Uuid, true) => "opt_uuid",
                (Ty::Json, true) => "opt_json",
                (Ty::Bool, true) => "opt_bool",
                (Ty::Date, true) => "opt_date",
                (Ty::DateTime, true) => "opt_datetime",
                // A column is never a file (a kept file is its id, an int), nor a nested value.
                (Ty::File | Ty::Nested, _) => "int",
            };
            let _ = writeln!(w, "                {}: r.{m}()?,", c.name);
        }
        let _ = writeln!(w, "            }})\n        }}");
        let _ = writeln!(w, "        pub fn json(&self, s: &mut String) {{\n            s.push('{{');");
        for (i, c) in q.cols.iter().enumerate() {
            let _ = writeln!(w, "            s.push_str({});", lit(&format!("{}\"{}\":", if i > 0 { "," } else { "" }, c.name)));
            let _ = writeln!(w, "            {}", json_scalar(c.ty, c.nullable, &format!("self.{}", c.name)));
        }
        let _ = writeln!(w, "            s.push('}}');\n        }}\n    }}\n");
    }

    // Db capability. The connection and the constructor are private to `sealed`, so the body
    // cannot reach the raw connection or queue a job the spec does not list.
    let late = late_begin(s);
    if late {
        let _ = writeln!(
            w,
            "    /// The database, limited to this script's declared queries. Its transaction opens at the first of them.\n    pub struct Db<'a> {{\n        c: ::kumi_rt::tx::Shared<'a>,\n    }}\n"
        );
        let _ = writeln!(w, "    impl<'a> Db<'a> {{\n        fn new(c: ::kumi_rt::tx::Shared<'a>) -> Db<'a> {{\n            Db {{ c }}\n        }}");
    } else {
        let _ =
            writeln!(w, "    /// The database, limited to this script's declared queries.\n    pub struct Db<'a> {{\n        c: &'a mut dyn Conn,\n    }}\n");
        let _ = writeln!(w, "    impl<'a> Db<'a> {{\n        fn new(c: &'a mut dyn Conn) -> Db<'a> {{\n            Db {{ c }}\n        }}");
    }
    for q in &s.queries {
        let query_at = w.len();
        let args: Vec<String> = q.args.iter().map(|(n, ty, opt)| format!("{n}: {}", query_arg(q, n, *ty, *opt))).collect();
        // A list travels as one value: a JSON text on SQLite, an array on PostgreSQL.
        let vals: Vec<String> = q
            .order
            .iter()
            .map(|n| match crate::sql::list_item(q, n) {
                Some(item) => format!(
                    "::kumi_rt::db::Arg::from(::kumi_rt::list::{}_{}({n}))",
                    if item == Ty::Int { "ints" } else { "texts" },
                    if app.database == Database::Postgres { "array" } else { "json" }
                ),
                None => format!("::kumi_rt::db::Arg::from({n})"),
            })
            .collect();
        let sql_text = if app.database == Database::Postgres && q.custom_plan {
            format!("{}{}", ::kumi_rt::db::CUSTOM_PLAN_PREFIX, q.positional)
        } else {
            q.positional.clone()
        };
        let sql = lit(&sql_text);
        let rn = q.rust_row();
        let sig = format!("        pub fn {}(&mut self{}{})", q.name, if args.is_empty() { "" } else { ", " }, args.join(", "));
        let _ = writeln!(w, "        /// `{}`", q.sql.split_whitespace().collect::<Vec<_>>().join(" "));
        match &q.returns {
            Returns::Exec => {
                let _ =
                    writeln!(w, "{sig} -> Result<i64, DbError> {{\n            self.c.exec_args({sql}, &[{}]).map(|n| n as i64)\n        }}", vals.join(", "));
            }
            Returns::Id => {
                let _ = writeln!(w, "{sig} -> Result<i64, DbError> {{\n            self.c.insert_args({sql}, &[{}])\n        }}", vals.join(", "));
            }
            Returns::Many => {
                let _ = writeln!(
                    w,
                    "{sig} -> Result<Vec<{rn}>, DbError> {{\n            let mut out = Vec::with_capacity(16);\n            self.c.query_each({sql}, &[{}], {}, {rn}::COLS, &mut |r| {{\n                out.push({rn}::read(r)?);\n                Ok(())\n            }})?;\n            Ok(out)\n        }}",
                    vals.join(", "),
                    lit(&q.name)
                );
            }
            Returns::OneOpt => {
                let _ = writeln!(
                    w,
                    "{sig} -> Result<Option<{rn}>, DbError> {{\n            let mut out = None;\n            self.c.query_one({sql}, &[{}], {}, {rn}::COLS, &mut |r| {{\n                out = Some({rn}::read(r)?);\n                Ok(())\n            }})?;\n            Ok(out)\n        }}",
                    vals.join(", "),
                    lit(&q.name)
                );
            }
            Returns::One => {
                let _ = writeln!(
                    w,
                    "{sig} -> Result<{rn}, DbError> {{\n            let mut out = None;\n            self.c.query_one({sql}, &[{}], {}, {rn}::COLS, &mut |r| {{\n                out = Some({rn}::read(r)?);\n                Ok(())\n            }})?;\n            out.ok_or_else(|| DbError(\"query `{}` returned no row\".to_string()))\n        }}",
                    vals.join(", "),
                    lit(&q.name),
                    q.name
                );
            }
            Returns::Scalar(ty, opt) => {
                let m = ty.name();
                if *opt {
                    let _ = writeln!(
                        w,
                        "{sig} -> Result<{}, DbError> {{\n            let mut out = None;\n            self.c.query_one({sql}, &[{}], {}, &[], &mut |r| {{\n                out = r.opt_{m}()?;\n                Ok(())\n            }})?;\n            Ok(out)\n        }}",
                        ty.rust(true),
                        vals.join(", "),
                        lit(&q.name)
                    );
                } else {
                    let _ = writeln!(
                        w,
                        "{sig} -> Result<{}, DbError> {{\n            let mut out = None;\n            self.c.query_one({sql}, &[{}], {}, &[], &mut |r| {{\n                out = Some(r.{m}()?);\n                Ok(())\n            }})?;\n            out.ok_or_else(|| DbError(\"query `{}` returned no row\".to_string()))\n        }}",
                        ty.rust(false),
                        vals.join(", "),
                        lit(&q.name),
                        q.name
                    );
                }
            }
        }
        if late {
            // The statement goes through the shared transaction, which opens at the first one
            // and is told whether this one changes rows.
            let method = w.split_off(query_at).replace("self.c.", &format!("self.c.borrow_mut().conn({})?.", !q.writes.is_empty()));
            w.push_str(&method);
        }
    }
    let read_queries: Vec<&Query> = s.queries.iter().filter(|q| q.writes.is_empty() && !matches!(q.returns, Returns::Exec | Returns::Id)).collect();
    let has_pipeline = !read_queries.is_empty() && !s.queries.iter().any(|q| q.name == "pipeline" || q.name == "run") && s.body.contains("pipeline");
    if has_pipeline {
        let _ = writeln!(
            w,
            "        /// Start a read-query pipeline: queue independent read queries and execute them in one database round trip.\n        #[allow(dead_code)]\n        pub fn pipeline<'b>(&'b mut self) -> DbPipeline<'a, 'b> {{\n            DbPipeline {{ db: self, queued: Vec::new() }}\n        }}"
        );
    }
    let _ = writeln!(w, "    }}\n");

    if has_pipeline {
        for q in &read_queries {
            let slot = format!("{}Slot", camel(&q.name));
            let _ = writeln!(
                w,
                "    /// Typed handle for pipelined query `{}`.\n    #[allow(dead_code)]\n    #[derive(Debug, Clone, Copy, PartialEq, Eq)]\n    pub struct {slot}(usize);\n",
                q.name
            );
        }
        let _ = writeln!(
            w,
            "    /// Queues independent read queries and runs them together in one wire round trip on PostgreSQL.\n    #[allow(dead_code)]\n    pub struct DbPipeline<'a, 'b> {{\n        db: &'b mut Db<'a>,\n        queued: Vec<(&'static str, Vec<Val>)>,\n    }}\n\n    #[allow(dead_code)]\n    impl<'a, 'b> DbPipeline<'a, 'b> {{"
        );
        for q in &read_queries {
            let args: Vec<String> = q.args.iter().map(|(n, ty, opt)| format!("{n}: {}", query_arg(q, n, *ty, *opt))).collect();
            let vals: Vec<String> = q
                .order
                .iter()
                .map(|n| match crate::sql::list_item(q, n) {
                    Some(item) => format!(
                        "::kumi_rt::list::{}_{}({n})",
                        if item == Ty::Int { "ints" } else { "texts" },
                        if app.database == Database::Postgres { "array" } else { "json" }
                    ),
                    None => format!("Val::from({n})"),
                })
                .collect();
            let sql_text = if app.database == Database::Postgres && q.custom_plan {
                format!("{}{}", ::kumi_rt::db::CUSTOM_PLAN_PREFIX, q.positional)
            } else {
                q.positional.clone()
            };
            let sql = lit(&sql_text);
            let slot = format!("{}Slot", camel(&q.name));
            let _ = writeln!(
                w,
                "        pub fn {}(&mut self{}{}) -> {slot} {{\n            let idx = self.queued.len();\n            self.queued.push(({sql}, vec![{}]));\n            {slot}(idx)\n        }}",
                q.name,
                if args.is_empty() { "" } else { ", " },
                args.join(", "),
                vals.join(", ")
            );
        }
        let exec_line =
            if late { "let rows = self.db.c.borrow_mut().conn(false)?.query_pipeline(&refs)?;" } else { "let rows = self.db.c.query_pipeline(&refs)?;" };
        let _ = writeln!(
            w,
            "        pub fn run(self) -> Result<DbPipelineOut, DbError> {{\n            let refs: Vec<(&str, &[Val])> = self.queued.iter().map(|(sql, args)| (*sql, args.as_slice())).collect();\n            {exec_line}\n            Ok(DbPipelineOut {{ rows }})\n        }}\n    }}\n"
        );
        let _ = writeln!(
            w,
            "    /// Results returned by a `DbPipeline::run` call.\n    #[allow(dead_code)]\n    pub struct DbPipelineOut {{\n        rows: Vec<Vec<Vec<Val>>>,\n    }}\n\n    #[allow(dead_code)]\n    impl DbPipelineOut {{"
        );
        for q in &read_queries {
            let rn = q.rust_row();
            let slot = format!("{}Slot", camel(&q.name));
            let qname = lit(&q.name);
            match &q.returns {
                Returns::Many => {
                    let _ = writeln!(
                        w,
                        "        pub fn {}(&self, slot: {slot}) -> Result<Vec<{rn}>, DbError> {{\n            let raw = self.rows.get(slot.0).ok_or_else(|| DbError(\"pipeline slot out of range\".to_string()))?;\n            let mut out = Vec::with_capacity(raw.len());\n            for row in raw {{\n                let mut r = ::kumi_rt::db::RowRef::vals(row, {qname}, {rn}::COLS);\n                out.push({rn}::read(&mut r)?);\n            }}\n            Ok(out)\n        }}",
                        q.name
                    );
                }
                Returns::OneOpt => {
                    let _ = writeln!(
                        w,
                        "        pub fn {}(&self, slot: {slot}) -> Result<Option<{rn}>, DbError> {{\n            let raw = self.rows.get(slot.0).ok_or_else(|| DbError(\"pipeline slot out of range\".to_string()))?;\n            match raw.first() {{\n                Some(row) => {{\n                    let mut r = ::kumi_rt::db::RowRef::vals(row, {qname}, {rn}::COLS);\n                    Ok(Some({rn}::read(&mut r)?))\n                }}\n                None => Ok(None),\n            }}\n        }}",
                        q.name
                    );
                }
                Returns::One => {
                    let _ = writeln!(
                        w,
                        "        pub fn {}(&self, slot: {slot}) -> Result<{rn}, DbError> {{\n            let raw = self.rows.get(slot.0).ok_or_else(|| DbError(\"pipeline slot out of range\".to_string()))?;\n            let row = raw.first().ok_or_else(|| DbError(\"query `{}` returned no row\".to_string()))?;\n            let mut r = ::kumi_rt::db::RowRef::vals(row, {qname}, {rn}::COLS);\n            {rn}::read(&mut r)\n        }}",
                        q.name, q.name
                    );
                }
                Returns::Scalar(ty, opt) => {
                    let m = ty.name();
                    if *opt {
                        let _ = writeln!(
                            w,
                            "        pub fn {}(&self, slot: {slot}) -> Result<{}, DbError> {{\n            let raw = self.rows.get(slot.0).ok_or_else(|| DbError(\"pipeline slot out of range\".to_string()))?;\n            match raw.first() {{\n                Some(row) => {{\n                    let mut r = ::kumi_rt::db::RowRef::vals(row, {qname}, &[]);\n                    r.opt_{m}()\n                }}\n                None => Ok(None),\n            }}\n        }}",
                            q.name,
                            ty.rust(true)
                        );
                    } else {
                        let _ = writeln!(
                            w,
                            "        pub fn {}(&self, slot: {slot}) -> Result<{}, DbError> {{\n            let raw = self.rows.get(slot.0).ok_or_else(|| DbError(\"pipeline slot out of range\".to_string()))?;\n            let row = raw.first().ok_or_else(|| DbError(\"query `{}` returned no row\".to_string()))?;\n            let mut r = ::kumi_rt::db::RowRef::vals(row, {qname}, &[]);\n            r.{m}()\n        }}",
                            q.name,
                            ty.rust(false),
                            q.name
                        );
                    }
                }
                Returns::Exec | Returns::Id => {}
            }
        }
        let _ = writeln!(w, "    }}\n");
    }

    // Jobs capability
    if !s.jobs.is_empty() {
        let _ = writeln!(
            w,
            "    /// The job queue, limited to the jobs this script declares.\n    pub struct JobQueue(Jobs, i64);\n\n    impl JobQueue {{\n        fn new(now_ms: i64) -> Self {{\n            Self(Jobs::default(), now_ms)\n        }}\n        fn into_parts(self) -> (Vec<Job>, Vec<(&'static str, String)>) {{\n            (self.0.queued, self.0.cancelled)\n        }}"
        );
        for j in &s.jobs {
            let Some(target) = app.specs.iter().find(|x| &x.id == j) else { continue };
            let fname = j.replace('/', "_");
            let args: Vec<String> = target.input.iter().map(|f| format!("{}: {}", f.name, f.rust_arg())).collect();
            let mut body = String::from("            let mut __kumi_p = String::from(\"{\");\n            let __kumi_s = &mut __kumi_p;\n");
            for (i, f) in target.input.iter().enumerate() {
                let _ = writeln!(body, "            __kumi_s.push_str({});", lit(&format!("{}\"{}\":", if i > 0 { "," } else { "" }, f.name)));
                let e = match (f.ty, f.optional) {
                    _ if f.list => json_list(f.ty, &f.name),
                    (Ty::Text | Ty::Uuid, false) => format!("::kumi_rt::json::str_into(s, {});", f.name),
                    (Ty::Text | Ty::Uuid, true) => {
                        format!("match {} {{ Some(v) => ::kumi_rt::json::str_into(s, v), None => s.push_str(\"null\") }}", f.name)
                    }
                    (Ty::Json, false) => format!("::kumi_rt::json::raw_into(s, {});", f.name),
                    (Ty::Json, true) => {
                        format!("match {} {{ Some(v) => ::kumi_rt::json::raw_into(s, v), None => s.push_str(\"null\") }}", f.name)
                    }
                    (ty, opt) => json_scalar(ty, opt, &f.name),
                };
                let _ = writeln!(body, "            {{ let s = &mut *__kumi_s; {e} }}");
            }
            body.push_str("            __kumi_s.push('}');\n");
            let max_att = target.job_retry.as_ref().map_or("None".to_string(), |r| format!("Some({})", r.max_attempts));
            let conc_lim = target.job_concurrency.as_ref().map_or("None".to_string(), |c| format!("Some({})", c.limit));
            let conc_key = match target.job_concurrency.as_ref().and_then(|c| c.key_field.as_deref()) {
                Some(kf) => match target.input.iter().find(|f| f.name == kf) {
                    Some(f) if f.optional => format!("{}.map(|__v| __v.to_string())", f.name),
                    Some(f) => format!("Some({}.to_string())", f.name),
                    None => "None".to_string(),
                },
                None => "None".to_string(),
            };
            let first_step = target.steps.first().map_or("None".to_string(), |st| format!("Some({}.to_string())", lit(st)));
            let _ = writeln!(w, "        /// Queue `{j}` to run after this script commits, `delay_ms` from now.");
            let _ = writeln!(w, "        pub fn {fname}(&mut self, __kumi_delay_ms: i64{}{}) {{", if args.is_empty() { "" } else { ", " }, args.join(", "));
            w.push_str(&body);
            let _ = writeln!(
                w,
                "            self.0.queued.push(Job {{ script: {}, payload: __kumi_p, delay_ms: __kumi_delay_ms, key: None, max_attempts: {max_att}, conc_key: {conc_key}, conc_limit: {conc_lim}, step: {first_step} }});\n        }}",
                lit(j)
            );
            let _ = writeln!(w, "        /// Queue `{j}` at most once under `key` (idempotent per `(script, key)`), `delay_ms` from now.");
            let _ = writeln!(
                w,
                "        pub fn {fname}_once(&mut self, __kumi_delay_ms: i64, __kumi_key: &str{}{}) {{",
                if args.is_empty() { "" } else { ", " },
                args.join(", ")
            );
            w.push_str(&body);
            let _ = writeln!(
                w,
                "            if !self.0.queued.iter().any(|q| q.script == {0} && q.key.as_deref() == Some(__kumi_key)) {{\n                self.0.queued.push(Job {{ script: {0}, payload: __kumi_p, delay_ms: __kumi_delay_ms, key: Some(__kumi_key.to_string()), max_attempts: {max_att}, conc_key: {conc_key}, conc_limit: {conc_lim}, step: {first_step} }});\n            }}\n        }}",
                lit(j)
            );
            let _ = writeln!(w, "        /// Queue `{j}` to run at epoch timestamp `run_at_ms` (or immediately if in the past).");
            let _ = writeln!(w, "        pub fn {fname}_at(&mut self, __kumi_run_at_ms: i64{}{}) {{", if args.is_empty() { "" } else { ", " }, args.join(", "));
            let _ = writeln!(w, "            let __kumi_delay_ms = __kumi_run_at_ms.saturating_sub(self.1).max(0);");
            w.push_str(&body);
            let _ = writeln!(
                w,
                "            self.0.queued.push(Job {{ script: {}, payload: __kumi_p, delay_ms: __kumi_delay_ms, key: None, max_attempts: {max_att}, conc_key: {conc_key}, conc_limit: {conc_lim}, step: {first_step} }});\n        }}",
                lit(j)
            );
            let _ = writeln!(w, "        /// Queue `{j}` at most once under `key` to run at epoch timestamp `run_at_ms`.");
            let _ = writeln!(
                w,
                "        pub fn {fname}_once_at(&mut self, __kumi_run_at_ms: i64, __kumi_key: &str{}{}) {{",
                if args.is_empty() { "" } else { ", " },
                args.join(", ")
            );
            let _ = writeln!(w, "            let __kumi_delay_ms = __kumi_run_at_ms.saturating_sub(self.1).max(0);");
            w.push_str(&body);
            let _ = writeln!(
                w,
                "            if !self.0.queued.iter().any(|q| q.script == {0} && q.key.as_deref() == Some(__kumi_key)) {{\n                self.0.queued.push(Job {{ script: {0}, payload: __kumi_p, delay_ms: __kumi_delay_ms, key: Some(__kumi_key.to_string()), max_attempts: {max_att}, conc_key: {conc_key}, conc_limit: {conc_lim}, step: {first_step} }});\n            }}\n        }}",
                lit(j)
            );
            let _ = writeln!(
                w,
                "        /// Cancel any pending (unclaimed) `{j}` job queued under `key`.\n        /// Calling `cancel_{fname}(key)` before `{fname}_once` / `{fname}_once_at` atomically reschedules it.\n        pub fn cancel_{fname}(&mut self, __kumi_key: &str) {{\n            self.0.queued.retain(|q| !(q.script == {0} && q.key.as_deref() == Some(__kumi_key)));\n            self.0.cancelled.push(({0}, __kumi_key.to_string()));\n        }}",
                lit(j)
            );
        }
        let _ = writeln!(w, "    }}\n");
    }
    // How the requests this script is sent are signed: the server checks each before the
    // script runs (`main` hands the same value over), and the script's tests sign theirs by it.
    if let Some(hook) = &s.webhook {
        let _ = writeln!(w, "    /// `[webhook]`.\n    #[allow(dead_code)]\n    pub const WEBHOOK: ::kumi_rt::webhook::Webhook = {};\n", hook.rust(&s.id));
    }
    // The hosts this script may send requests to.
    if !s.http.is_empty() {
        let _ = writeln!(w, "    /// `http` under [effects].\n    static HTTP_HOSTS: &[::kumi_rt::outbound::Host] = &[");
        let opt = |v: &Option<String>| v.as_ref().map_or("None".to_string(), |x| format!("Some({})", lit(x)));
        for h in &s.http {
            let opt_u64 = |v: Option<u64>| v.map_or("None".to_string(), |x| format!("Some({x})"));
            let opt_usize = |v: Option<usize>| v.map_or("None".to_string(), |x| format!("Some({x})"));
            let json_secs = h.json_secrets.iter().map(|(p, s)| format!("({}, {})", lit(p), lit(s))).collect::<Vec<_>>().join(", ");
            let _ = writeln!(
                w,
                "        ::kumi_rt::outbound::Host {{ host: {}, secret: {}, header: {}, answer: ({}, {}), headers: &[{}], bearer: {}, field: {}, timeout_secs: {}, max_bytes: {}, user_agent: {}, follow_redirects: {}, basic: {}, raw_authorization: {}, upgrade_http: {}, allow_http: {}, allow_private: {}, json_secrets: &[{}] }},",
                lit(&h.host),
                opt(&h.secret),
                opt(&h.header),
                h.answer.0,
                lit(&h.answer.1),
                h.headers.iter().map(|n| lit(n)).collect::<Vec<_>>().join(", "),
                h.bearer,
                opt(&h.field),
                opt_u64(h.timeout_secs),
                opt_usize(h.max_bytes),
                h.user_agent.as_deref().or(app.default_user_agent.as_deref()).map_or("None".to_string(), |x| format!("Some({})", lit(x))),
                h.follow_redirects,
                h.basic,
                h.raw_authorization,
                h.upgrade_http,
                h.allow_http,
                h.allow_private,
                json_secs,
            );
        }
        let _ = writeln!(w, "    ];\n");
    }
    // Cx
    let _ = writeln!(w, "    /// Everything this script may touch.\n    pub struct Cx<'a> {{\n        pub db: Db<'a>,");
    let has_auth_refused = s.kind != Kind::Job && s.actor == ActorRule::Public && (app.api_keys.is_some() || !app.jwt.is_empty());
    if s.kind != Kind::Job {
        let _ = writeln!(w, "        pub actor: {},", if s.actor == ActorRule::Public { "Option<Actor>" } else { "Actor" });
        if app.api_keys.is_some() {
            let _ = writeln!(
                w,
                "        /// API key metadata when authenticated via `[api_keys]`; `None` for session or anonymous callers.\n        pub api_key: Option<ApiKey>,"
            );
        }
        if has_auth_refused {
            let _ = writeln!(
                w,
                "        /// True when the caller presented an API key or bearer JWT that was invalid, expired, or revoked.\n        pub auth_refused: bool,\n        /// Which credential kind was refused (`Some(\"api_key\")` or `Some(\"jwt\")`), or `None`.\n        pub auth_refused_kind: Option<&'static str>,"
            );
        }
    }
    let _ = writeln!(w, "        /// Now, in Unix milliseconds. Fixed for the whole call.\n        pub now: i64,\n        pub rng: Rng,");
    if s.mail {
        let _ = writeln!(w, "        pub mail: Mailbox,");
    }
    if !s.jobs.is_empty() {
        let _ = writeln!(w, "        pub jobs: JobQueue,");
    }
    if s.session {
        let _ = writeln!(w, "        pub session: Session,");
    }
    if s.files {
        let _ = writeln!(w, "        pub files: ::kumi_rt::files::Files,");
    }
    if s.password {
        let _ = writeln!(w, "        pub password: ::kumi_rt::password::Password,");
    }
    if !s.http.is_empty() {
        let _ = writeln!(w, "        pub http: ::kumi_rt::outbound::Http<'a>,");
    }
    if s.webhook.is_some() {
        let _ = writeln!(w, "        /// The signed request's body, read by path.\n        pub payload: ::kumi_rt::webhook::Payload,");
    }
    if s.flags.is_some() {
        let _ = writeln!(w, "        /// The app's feature flags, as they were when the call began.\n        pub flags: ::kumi_rt::flags::Flags,");
    }
    if s.request_meta {
        let _ = writeln!(w, "        /// Opt-in request metadata (User-Agent, Referer, HMAC-hashed IP).\n        pub meta: &'a RequestMeta,");
    }
    if !s.cookies.is_empty() {
        if s.kind == Kind::Action {
            let _ = writeln!(w, "        /// Declared cookies (`cx.cookies.get`, `.set`, `.clear`).\n        pub cookies: ::kumi_rt::run::Cookies,");
        } else {
            let _ = writeln!(w, "        /// Declared cookies (read-only on pages: `cx.cookies.get`).\n        pub cookies: &'a ::kumi_rt::run::Cookies,");
        }
    }
    if !s.secrets.is_empty() {
        let _ = writeln!(
            w,
            "        /// Constant-time secret comparisons (`cx.secrets.equals(\"NAME\", value)`, `.is_set(\"NAME\")`).\n        pub secrets: ::kumi_rt::run::Secrets,"
        );
    }
    if !s.env_vars.is_empty() {
        let _ = writeln!(w, "        /// Declared non-secret config env vars (`cx.env.get(\"NAME\")`).\n        pub env: ::kumi_rt::run::AppEnv,");
    }
    if s.crypto {
        let _ = writeln!(
            w,
            "        /// Authenticated encryption at rest (`cx.crypto.seal(&plain)` / `.open(&cipher)` / `.try_open(&cipher)`).\n        pub crypto: ::kumi_rt::crypto::Crypto,"
        );
    }
    if s.kind == Kind::Job {
        let _ = writeln!(
            w,
            "        /// Job execution metadata (`cx.job.attempt()`, `.max_attempts()`, `.is_last_attempt()`, `.elapsed_ms()`).\n        pub job: ::kumi_rt::run::JobInfo,"
        );
    }
    if !s.steps.is_empty() {
        let _ = writeln!(
            w,
            "        /// Multi-step durable job cursor (`cx.steps.current()`, `.advance(delay_ms)`, `.goto(\"step\", delay_ms)`).\n        pub steps: ::kumi_rt::run::JobSteps,"
        );
    }
    if s.sse_action {
        let _ = writeln!(
            w,
            "        /// Live Server-Sent Events stream (`cx.stream.event`, `.json`, `.data`, `.comment`, `.is_closed`).\n        pub stream: ::kumi_rt::stream::EventStream,"
        );
    }
    let can_set_status = s.kind == Kind::Action && s.file_out.is_none() && s.body.contains("status");
    let can_set_retry_after = s.kind != Kind::Job && s.body.contains("retry_after");
    if can_set_status {
        let _ = writeln!(w, "        _status: Option<u16>,\n        _status_err: Option<DbError>,");
    }
    if can_set_retry_after {
        let _ = writeln!(w, "        _retry_after: Option<u32>,\n        _retry_after_err: Option<DbError>,");
    }
    let _ = writeln!(w, "    }}\n");
    if can_set_status || can_set_retry_after {
        let _ = writeln!(w, "    impl<'a> Cx<'a> {{");
        if can_set_status {
            let allow_204 = s.output.is_empty();
            let _ = writeln!(
                w,
                "        /// Choose this action's HTTP success status dynamically (`200`, `201`, `202`{0}).\n        #[allow(dead_code)]\n        pub fn status(&mut self, code: u16) {{\n            if matches!(code, 200..=202){1} {{\n                self._status = Some(code);\n            }} else {{\n                self._status_err = Some(DbError(format!(\"cx.status({{code}}) is not allowed here (use 200, 201, 202{0})\")));\n            }}\n        }}",
                if allow_204 { ", or `204`" } else { "" },
                if allow_204 { " || code == 204" } else { "" }
            );
        }
        if can_set_retry_after {
            let _ = writeln!(
                w,
                "        /// Set the `Retry-After` response header in seconds (`1..=86400`) on an error answer,\n        /// overriding any static `retry_after` declared on the error.\n        #[allow(dead_code)]\n        pub fn retry_after(&mut self, secs: i64) {{\n            if (1..=86_400).contains(&secs) {{\n                self._retry_after = Some(secs as u32);\n            }} else {{\n                self._retry_after_err = Some(DbError(format!(\"cx.retry_after({{secs}}) is out of range (must be 1..=86400 seconds)\")));\n            }}\n        }}"
            );
        }
        let _ = writeln!(w, "    }}\n");
    }

    // The shape of each nested input field, made once.
    for f in s.input.iter().filter(|f| f.ty == Ty::Nested) {
        let _ = writeln!(
            w,
            "    /// What `{0}` may be: every rule of its type, as the runtime's reader holds it.\n    pub fn {1}() -> &'static ::kumi_rt::nested::Shape {{\n        static SHAPE: ::std::sync::OnceLock<::kumi_rt::nested::Shape> = ::std::sync::OnceLock::new();\n        SHAPE.get_or_init(|| {2})\n    }}\n",
            f.name,
            shape_fn(&f.name),
            shape_expr(&crate::spec::field_shape(&s.types, f))
        );
    }

    // parse
    let _ = writeln!(
        w,
        "    /// Read the input out of request fields. Types only; `validate` applies the rules.\n{}    pub fn parse(f: &Fields<'_>) -> Result<Input, Error> {{",
        if slim { "    #[inline(never)]\n" } else { "" }
    );
    let push_err_lit = |msg: &str| format!("if !__errs.is_empty() {{ __errs.push('\\n'); }} __errs.push_str({});", lit(msg));
    let push_err_expr = |expr: &str| format!("if !__errs.is_empty() {{ __errs.push('\\n'); }} __errs.push_str({expr});");
    if s.input.is_empty() {
        let _ = writeln!(w, "        let _ = f;\n        Ok(Input {{}})\n    }}\n");
    } else {
        let _ = writeln!(w, "        let mut __errs = String::new();");
        for f in &s.input {
            let wire = f.wire_name();
            if f.ty == Ty::Nested {
                // A nested value is held to every rule of its type as it is read, by the one
                // reader both engines share; what breaks a rule is named by its path.
                let n = &f.name;
                let ty = f.obj.as_deref().unwrap_or("Input");
                let shape = format!("{}()", shape_fn(n));
                let (some, none) = if f.list {
                    (
                        format!("Some(v.items().iter().map({ty}::from_val).collect::<Vec<{ty}>>())"),
                        format!(
                            "match ::kumi_rt::nested::check(&::kumi_rt::json::Json::Arr(Vec::new()), shape, NAME, false) {{ Ok(_) => Some(Vec::new()), Err(why) => {{ {} None }} }}",
                            push_err_expr("&why")
                        ),
                    )
                } else if f.nullable {
                    (format!("Some(Some(Some({ty}::from_val(&v))))"), "if f.is_null(NAME) { Some(Some(None)) } else { Some(None) }".to_string())
                } else if f.optional {
                    (format!("Some(Some({ty}::from_val(&v)))"), "Some(None)".to_string())
                } else {
                    (format!("Some({ty}::from_val(&v))"), format!("{{ {} None }}", push_err_lit(&format!("{wire}: is required"))))
                };
                let _ = writeln!(
                    w,
                    "        let {n} = {{\n            const NAME: &str = {};\n            let shape = {shape};\n            match ::kumi_rt::nested::read(f, NAME, shape) {{\n                Ok(Some(v)) => {some},\n                Ok(None) => {none},\n                Err(why) => {{ {} None }},\n            }}\n        }};",
                    lit(wire),
                    push_err_expr("&why")
                );
                continue;
            }
            if f.ty == Ty::File {
                // A file is held to its rule as it is read: its size, and what its bytes are.
                let n = &f.name;
                let rule = format!(
                    "&::kumi_rt::files::Rule {{ max_bytes: {}, accept: &[{}] }}",
                    f.max_bytes.unwrap_or(0),
                    f.accept.iter().map(|a| lit(a)).collect::<Vec<_>>().join(", ")
                );
                let bad = format!(
                    "Err(why) => {{ if !__errs.is_empty() {{ __errs.push('\\n'); }} __errs.push_str({}); __errs.push_str(&why); None }},",
                    lit(&format!("{wire}: "))
                );
                if f.list {
                    let _ =
                        writeln!(w, "        let {n} = match f.files({}, {rule}) {{\n            Ok(v) => Some(v),\n            {bad}\n        }};", lit(wire));
                } else {
                    let (some, none) = if f.optional {
                        ("Some(Some(v))".to_string(), "Some(None)".to_string())
                    } else {
                        ("Some(v)".to_string(), format!("{{ {} None }}", push_err_lit(&format!("{wire}: is required"))))
                    };
                    let _ = writeln!(
                        w,
                        "        let {n} = match f.file({}, {rule}) {{\n            Ok(Some(v)) => {some},\n            Ok(None) => {none},\n            {bad}\n        }};",
                        lit(wire)
                    );
                }
                continue;
            }
            let (m, kind) = match f.ty {
                Ty::File | Ty::Nested => unreachable!("read above"),
                Ty::Int => ("int", "a whole number"),
                Ty::Float => ("float", "a number"),
                Ty::Text => ("text", "text"),
                Ty::Bool => ("bool", "true or false"),
                Ty::Date => ("date", "a date like 2026-12-31"),
                Ty::DateTime => ("datetime", "a time like 2026-12-31T09:30:00Z"),
                Ty::Uuid => ("uuid", "a UUID like 550e8400-e29b-41d4-a716-446655440000"),
                Ty::Json => ("json_text", "valid JSON"),
            };
            let n = &f.name;
            if f.list {
                let some = if f.optional { format!("Some(f.has_list({}).then_some(v))", lit(wire)) } else { "Some(v)".to_string() };
                let list_kind = match f.ty {
                    Ty::Float => "numbers",
                    Ty::Bool => "booleans",
                    Ty::Int => "whole numbers",
                    Ty::Uuid => "UUIDs",
                    _ => "texts",
                };
                let _ = writeln!(
                    w,
                    "        let {n} = match f.{m}s({}) {{\n            Ok(v) => {some},\n            Err(_) => {{ {} None }},\n        }};",
                    lit(wire),
                    push_err_lit(&format!("{wire}: must be a list of {list_kind}")),
                );
                continue;
            }
            let (some, null_arm, none) = if f.nullable {
                ("Some(Some(Some(v)))", format!("            Ok(None) if f.is_null({}) => Some(Some(None)),\n", lit(wire)), "Some(None)".to_string())
            } else if f.optional {
                ("Some(Some(v))", String::new(), "Some(None)".to_string())
            } else if f.ty == Ty::Bool {
                ("Some(v)", String::new(), "Some(false)".to_string())
            } else {
                ("Some(v)", String::new(), format!("{{ {} None }}", push_err_lit(&format!("{wire}: is required"))))
            };
            // An optional text that is trimmed: from a form, a value of only spaces is a field
            // left empty, as an empty one is. From JSON it is a value, and the rules decide.
            let blank = if f.optional && f.trim && f.ty == Ty::Text {
                format!("            Ok(Some(v)) if !f.typed(&[{}]).is_empty() && v.trim().is_empty() => Some(None),\n", lit(wire))
            } else {
                String::new()
            };
            let _ = writeln!(
                w,
                "        let {n} = match f.{m}({}) {{\n{blank}            Ok(Some(v)) => {some},\n{null_arm}            Ok(None) => {none},\n            Err(_) => {{ {} None }},\n        }};",
                lit(wire),
                push_err_lit(&format!("{wire}: must be {kind}")),
            );
        }
        let _ = writeln!(w, "        if !__errs.is_empty() {{\n            return Err(Error::Invalid(__errs));\n        }}");
        let fields: Vec<String> = s.input.iter().map(|f| format!("{0}: {0}.unwrap()", f.name)).collect();
        let _ = writeln!(w, "        Ok(Input {{ {} }})\n    }}\n", fields.join(", "));
    }

    // validate
    let _ = writeln!(
        w,
        "    /// Apply the rules from [input].\n{}    pub fn validate(input: &Input) -> Result<(), Error> {{",
        if slim { "    #[inline(never)]\n" } else { "" }
    );
    let mut vbody = String::new();
    let mut any = false;
    for f in &s.input {
        let n = &f.name;
        let wire = f.wire_name();
        let mut checks = Vec::new();
        match f.ty {
            Ty::Int => {
                if let Some(lo) = f.min {
                    if dynamic_bounds {
                        let k = lit(&format!("{}:{n}:min", s.id));
                        checks.push(format!("let lo = ::kumi_rt::test::bound({k}, i64::MIN); if *v < lo {{ if !__errs.is_empty() {{ __errs.push('\\n'); }} __errs.push_str({}); ::kumi_rt::json::int_into(&mut __errs, lo); break 'check; }}", lit(&format!("{wire}: must be at least "))));
                    } else {
                        checks.push(format!("if *v < {lo} {{ {} break 'check; }}", push_err_lit(&format!("{wire}: must be at least {lo}"))));
                    }
                }
                if let Some(hi) = f.max {
                    if dynamic_bounds {
                        let k = lit(&format!("{}:{n}:max", s.id));
                        checks.push(format!("let hi = ::kumi_rt::test::bound({k}, i64::MAX); if *v > hi {{ if !__errs.is_empty() {{ __errs.push('\\n'); }} __errs.push_str({}); ::kumi_rt::json::int_into(&mut __errs, hi); break 'check; }}", lit(&format!("{wire}: must be at most "))));
                    } else {
                        checks.push(format!("if *v > {hi} {{ {} break 'check; }}", push_err_lit(&format!("{wire}: must be at most {hi}"))));
                    }
                }
            }
            Ty::Text => {
                if let Some(lo) = f.min {
                    if dynamic_bounds {
                        let k = lit(&format!("{}:{n}:min", s.id));
                        checks.push(format!(
                            "let lo = ::kumi_rt::test::bound({k}, 0); if (v.chars().count() as i64) < lo {{ if !__errs.is_empty() {{ __errs.push('\\n'); }} if lo == 1 {{ __errs.push_str({}); }} else {{ __errs.push_str({}); ::kumi_rt::json::int_into(&mut __errs, lo); __errs.push_str(\" characters\"); }} break 'check; }}",
                            lit(&format!("{wire}: must not be empty")),
                            lit(&format!("{wire}: must be at least "))
                        ));
                    } else {
                        let msg = if lo == 1 { "must not be empty".to_string() } else { format!("must be at least {lo} characters") };
                        checks.push(format!("if (v.chars().count() as i64) < {lo} {{ {} break 'check; }}", push_err_lit(&format!("{wire}: {msg}"))));
                    }
                }
                if let Some(hi) = f.max {
                    if dynamic_bounds {
                        let k = lit(&format!("{}:{n}:max", s.id));
                        checks.push(format!(
                            "let hi = ::kumi_rt::test::bound({k}, i64::MAX); if (v.chars().count() as i64) > hi {{ if !__errs.is_empty() {{ __errs.push('\\n'); }} __errs.push_str({}); ::kumi_rt::json::int_into(&mut __errs, hi); __errs.push_str(\" characters\"); break 'check; }}",
                            lit(&format!("{wire}: must be at most "))
                        ));
                    } else {
                        checks.push(format!(
                            "if (v.chars().count() as i64) > {hi} {{ {} break 'check; }}",
                            push_err_lit(&format!("{wire}: must be at most {hi} characters"))
                        ));
                    }
                }
                if !f.one_of.is_empty() {
                    let opts: Vec<String> = f.one_of.iter().map(|x| lit(x)).collect();
                    checks.push(format!(
                        "if ![{}].contains(&v.as_str()) {{ {} break 'check; }}",
                        opts.join(", "),
                        push_err_lit(&format!("{wire}: must be one of {}", f.one_of.join(", ")))
                    ));
                }
            }
            Ty::Float => {
                checks.push(format!("if !v.is_finite() {{ {} break 'check; }}", push_err_lit(&format!("{wire}: must be a finite number"))));
                if let Some(lo) = f.min_f {
                    checks.push(format!("if *v < {lo:?}_f64 {{ {} break 'check; }}", push_err_lit(&format!("{wire}: must be at least {lo}"))));
                }
                if let Some(hi) = f.max_f {
                    checks.push(format!("if *v > {hi:?}_f64 {{ {} break 'check; }}", push_err_lit(&format!("{wire}: must be at most {hi}"))));
                }
            }
            Ty::Uuid => {
                checks.push(format!(
                    "if ::kumi_rt::fmt::parse_uuid(v).is_none() {{ {} break 'check; }}",
                    push_err_lit(&format!("{wire}: must be a UUID like 550e8400-e29b-41d4-a716-446655440000"))
                ));
            }
            Ty::Json => {
                checks.push(format!("if ::kumi_rt::json::parse(v).is_err() {{ {} break 'check; }}", push_err_lit(&format!("{wire}: must be valid JSON"))));
            }
            Ty::Bool | Ty::Date | Ty::DateTime | Ty::File => {}
            // Held to its type's rules here too, though `parse` held what a caller sent to
            // them already: `call` is also given values that code made (a test's, a drawn
            // one), and a body never sees a value that breaks a rule.
            Ty::Nested => {
                any = true;
                // One that may be absent and is: nothing to hold.
                let (open, value, close) = if f.nullable && !f.list {
                    (format!("        if let Some(Some(v)) = &input.{n} {{\n"), "v.to_val()".to_string(), "        }\n")
                } else if f.optional && !f.list {
                    (format!("        if let Some(v) = &input.{n} {{\n"), "v.to_val()".to_string(), "        }\n")
                } else {
                    (String::new(), to_val(f, &format!("input.{n}")), "")
                };
                let _ = write!(
                    vbody,
                    "{open}        if let Err(why) = ::kumi_rt::nested::holds(&{value}, {}(), {}) {{\n            {}\n        }}\n{close}",
                    shape_fn(n),
                    lit(wire),
                    push_err_expr("&why")
                );
                continue;
            }
        }
        if f.list {
            any = true;
            let _ = writeln!(vbody, "        'check: {{");
            if f.optional {
                let _ = writeln!(vbody, "            let Some(items) = &input.{n} else {{break 'check;}};");
            } else {
                let _ = writeln!(vbody, "            let items = &input.{n};");
            }
            if let Some(lo) = f.min_items {
                let msg = if lo == 1 { "must have at least one item".to_string() } else { format!("must have at least {lo} items") };
                let _ = writeln!(
                    vbody,
                    "            if (items.len() as i64) < {lo} {{\n                {}\n                break 'check;\n            }}",
                    push_err_lit(&format!("{wire}: {msg}"))
                );
            }
            if let Some(hi) = f.max_items {
                let _ = writeln!(
                    vbody,
                    "            if (items.len() as i64) > {hi} {{\n                {}\n                break 'check;\n            }}",
                    push_err_lit(&format!("{wire}: must have at most {hi} items"))
                );
            }
            if !checks.is_empty() {
                let _ = writeln!(vbody, "            for v in items {{");
                for c in checks {
                    let _ = writeln!(vbody, "                {c}");
                }
                let _ = writeln!(vbody, "            }}");
            }
            let _ = writeln!(vbody, "        }}");
            continue;
        }
        if checks.is_empty() {
            continue;
        }
        any = true;
        if f.nullable {
            let _ = writeln!(vbody, "        if let Some(Some(v)) = &input.{n} {{\n            'check: {{");
        } else if f.optional {
            let _ = writeln!(vbody, "        if let Some(v) = &input.{n} {{\n            'check: {{");
        } else {
            let _ = writeln!(vbody, "        'check: {{\n            let v = &input.{n};");
        }
        for c in checks {
            let _ = writeln!(vbody, "            {c}");
        }
        if f.optional {
            let _ = writeln!(vbody, "            }}\n        }}");
        } else {
            let _ = writeln!(vbody, "        }}");
        }
    }
    if any {
        let _ = writeln!(w, "        let mut __errs = String::new();");
        w.push_str(&vbody);
        let _ = writeln!(w, "        if !__errs.is_empty() {{\n            return Err(Error::Invalid(__errs));\n        }}");
    } else {
        let _ = writeln!(w, "        let _ = input;");
    }
    let _ = writeln!(w, "        Ok(())\n    }}\n");

    // call
    // For slim non-test builds of effect-free pages/actions, bypass `Effects` / `Outcome` and
    // commit directly so LLVM never instantiates `Effects` drop glue or 10 empty Vec drops per script.
    let direct_call = slim
        && !is_form_target
        && s.kind != Kind::Job
        && !s.mail
        && s.jobs.is_empty()
        && !s.session
        && !(!s.cookies.is_empty() && s.kind == Kind::Action)
        && s.http.is_empty()
        && !s.files
        && s.steps.is_empty()
        && !can_set_status
        && !can_set_retry_after;
    if !direct_call {
        let _ = writeln!(w, "    fn fail(e: Error) -> Outcome<Output, Error> {{\n        Outcome {{ result: Err(e), effects: Effects::default() }}\n    }}\n");
    }
    let fail_ret_val = |expr: &str| if direct_call { format!("Err({expr})") } else { format!("fail({expr})") };
    let _ = writeln!(
        w,
        "    /// Run the script once: check the caller, validate, open a transaction, run the body,\n    /// then commit with its queued effects or roll everything back."
    );
    let _ = writeln!(
        w,
        "{}    pub fn call(env: &mut Env, actor: Option<Actor>, {}input: Input) -> {} {{",
        if slim { "    #[inline(never)]\n" } else { "" },
        if s.input.iter().any(|f| f.trim) { "mut " } else { "" },
        if direct_call { "Result<Output, Error>" } else { "Outcome<Output, Error>" }
    );
    match (&s.actor, s.kind) {
        (_, Kind::Job) => {
            let _ = writeln!(w, "        let _ = actor;");
        }
        (ActorRule::Public, _) => {}
        (ActorRule::User, _) => {
            let _ = writeln!(w, "        let Some(actor) = actor else {{ return {} }};", fail_ret_val("Error::Unauthorized"));
        }
        (ActorRule::Key, _) => {
            let _ = writeln!(w, "        let Some(actor) = actor else {{ return {} }};", fail_ret_val("Error::Unauthorized"));
            let _ = writeln!(w, "        if !actor.by_key {{\n            return {};\n        }}", fail_ret_val("Error::Forbidden"));
        }
        (ActorRule::Roles(roles), _) => {
            let _ = writeln!(w, "        let Some(actor) = actor else {{ return {} }};", fail_ret_val("Error::Unauthorized"));
            let none: Vec<String> = roles.iter().map(|r| format!("actor.role != {}", lit(r))).collect();
            let _ = writeln!(w, "        if {} {{\n            return {};\n        }}", none.join(" && "), fail_ret_val("Error::Forbidden"));
        }
    }
    for f in s.input.iter().filter(|f| f.trim) {
        let blanks = if f.drops_blank_items() { ".filter(|v| !v.is_empty())" } else { "" };
        if f.list && f.optional {
            let _ = writeln!(w, "        input.{0} = input.{0}.map(|items| items.iter().map(|v| v.trim().to_string()){blanks}.collect());", f.name);
        } else if f.list {
            let _ = writeln!(w, "        input.{0} = input.{0}.iter().map(|v| v.trim().to_string()){blanks}.collect();", f.name);
        } else if f.nullable {
            let _ = writeln!(w, "        input.{0} = input.{0}.map(|o| o.map(|v| v.trim().to_string()));", f.name);
        } else if f.optional {
            let _ = writeln!(w, "        input.{0} = input.{0}.map(|v| v.trim().to_string());", f.name);
        } else {
            let _ = writeln!(w, "        input.{0} = input.{0}.trim().to_string();", f.name);
        }
    }
    let _ = writeln!(w, "        if let Err(e) = validate(&input) {{\n            return {};\n        }}", fail_ret_val("e"));
    if let Some(table) = &s.flags {
        // In a server this is a pointer to what is in memory; in a test, the table read once.
        let _ = writeln!(w, "        let flags = ::kumi_rt::flags::load(&mut *env.conn, {});", lit(table));
    }
    // On PostgreSQL a transaction can be stopped through no fault of the script, because it
    // collided with another one. Nothing it did has taken effect and its mail and jobs were
    // only buffered, so the call runs again from the start, with the same clock and seed.
    let pad = if retries { "    " } else { "" };
    let http = !s.http.is_empty();
    if http && retries {
        // The answers a call got are kept across its runs: a run that the database made
        // start over is handed them instead of asking the other server twice.
        let _ = writeln!(w, "        let mut http_memo = ::kumi_rt::outbound::Memo::default();");
    }
    if retries {
        let _ = writeln!(w, "        let mut attempt = 0u32;\n        loop {{");
    }
    if !s.cookies.is_empty() && s.kind != Kind::Action {
        let names: Vec<String> = s.cookies.iter().map(|n| lit(n)).collect();
        let _ = writeln!(w, "{pad}        let __kumi_cookies = ::kumi_rt::run::Cookies::new(&[{}], env.cookies);", names.join(", "));
    }
    if late {
        // In a block of its own: everything that borrows the connection ends with it.
        if direct_call {
            let _ = writeln!(w, "{pad}        let result = {{");
        } else {
            let _ = writeln!(w, "{pad}        let (result, effects) = {{");
        }
        if s.read_committed {
            let _ =
                writeln!(w, "{pad}        let tx = ::kumi_rt::tx::Tx::share_with_isolation(&mut *env.conn, {}, env.job.is_some(), true);", writes_anything(s));
        } else {
            let _ = writeln!(w, "{pad}        let tx = ::kumi_rt::tx::Tx::share(&mut *env.conn, {}, env.job.is_some());", writes_anything(s));
        }
        let _ = writeln!(w, "{pad}        let mut cx = Cx {{\n{pad}            db: Db::new(tx.clone()),");
    } else if no_tx {
        let _ = writeln!(w, "{pad}        let mut cx = Cx {{\n{pad}            db: Db::new(&mut *env.conn),");
    } else {
        let begin_fn = if s.read_committed { "begin_read_committed" } else { "begin" };
        let _ = writeln!(
            w,
            "{pad}        if let Err(e) = env.conn.{begin_fn}({}) {{\n{pad}            return {};\n{pad}        }}",
            writes_anything(s),
            fail_ret_val("Error::Db(e)")
        );
        let _ = writeln!(w, "{pad}        let mut cx = Cx {{\n{pad}            db: Db::new(&mut *env.conn),");
    }
    if s.kind != Kind::Job {
        let _ = writeln!(w, "{pad}            actor{},", if retries { ": actor.clone()" } else { "" });
        if app.api_keys.is_some() {
            let _ = writeln!(w, "{pad}            api_key: env.api_key.clone(),");
        }
        if has_auth_refused {
            let _ = writeln!(w, "{pad}            auth_refused: env.auth_refused.is_some(),");
            let _ = writeln!(w, "{pad}            auth_refused_kind: env.auth_refused,");
        }
    }
    let _ = writeln!(w, "{pad}            now: env.now_ms,\n{pad}            rng: Rng::new(env.seed),");
    if s.mail {
        let _ = writeln!(w, "{pad}            mail: Mailbox::default(),");
    }
    if !s.jobs.is_empty() {
        let _ = writeln!(w, "{pad}            jobs: JobQueue::new(env.now_ms),");
    }
    if s.session {
        let _ = writeln!(w, "{pad}            session: Session::default(),");
    }
    if s.files {
        let _ = writeln!(w, "{pad}            files: ::kumi_rt::files::Files::new(env.seed, {}),", lit(&s.id));
    }
    if s.password {
        // In a test build the cost is the lowest there is: the script's code is the same,
        // the server's setting is not.
        let _ = writeln!(w, "{pad}            password: ::kumi_rt::password::Password::new(env.seed, cfg!(test)),");
    }
    if http {
        let _ = writeln!(
            w,
            "{pad}            http: ::kumi_rt::outbound::Http::new(SCRIPT, HTTP_HOSTS, tx.clone(), env.seed, env.job.is_some(), cfg!(test), {}),",
            if retries { "::std::mem::take(&mut http_memo)" } else { "::kumi_rt::outbound::Memo::default()" }
        );
    }
    if s.webhook.is_some() {
        let _ = writeln!(w, "{pad}            payload: ::kumi_rt::webhook::Payload::new(env.body),");
    }
    if s.flags.is_some() {
        let _ = writeln!(w, "{pad}            flags: flags.clone(),");
    }
    if s.request_meta {
        let _ = writeln!(w, "{pad}            meta: env.meta.unwrap_or(&::kumi_rt::run::EMPTY_META),");
    }
    if !s.cookies.is_empty() {
        if s.kind == Kind::Action {
            let names: Vec<String> = s.cookies.iter().map(|n| lit(n)).collect();
            let _ = writeln!(w, "{pad}            cookies: ::kumi_rt::run::Cookies::new(&[{}], env.cookies),", names.join(", "));
        } else {
            let _ = writeln!(w, "{pad}            cookies: &__kumi_cookies,");
        }
    }
    if !s.secrets.is_empty() {
        let names: Vec<String> = s.secrets.iter().map(|n| lit(n)).collect();
        let _ = writeln!(w, "{pad}            secrets: ::kumi_rt::run::Secrets::for_call(&[{}], cfg!(test)),", names.join(", "));
    }
    if !s.env_vars.is_empty() {
        let names: Vec<String> = s.env_vars.iter().map(|n| lit(n)).collect();
        let _ = writeln!(w, "{pad}            env: ::kumi_rt::run::AppEnv::for_call(&[{}], cfg!(test)),", names.join(", "));
    }
    if s.crypto {
        let _ = writeln!(w, "{pad}            crypto: ::kumi_rt::crypto::Crypto::for_call(env.seed, cfg!(test)),");
    }
    if s.kind == Kind::Job {
        let max_att = s.job_retry.as_ref().map_or(kumi_rt::worker::MAX_ATTEMPTS, |r| r.max_attempts);
        let _ = writeln!(w, "{pad}            job: ::kumi_rt::run::JobInfo::for_call({max_att}),");
    }
    if !s.steps.is_empty() {
        let names: Vec<String> = s.steps.iter().map(|st| lit(st)).collect();
        let _ = writeln!(w, "{pad}            steps: ::kumi_rt::run::JobSteps::for_call(&[{}]),", names.join(", "));
    }
    if s.sse_action {
        let _ = writeln!(w, "{pad}            stream: ::kumi_rt::stream::EventStream::new(),");
    }
    if can_set_status {
        let _ = writeln!(w, "{pad}            _status: None,\n{pad}            _status_err: None,");
    }
    if can_set_retry_after {
        let _ = writeln!(w, "{pad}            _retry_after: None,\n{pad}            _retry_after_err: None,");
    }
    let _ = writeln!(
        w,
        "{pad}        }};\n{pad}        let result: Result<Output, Error> = super::body::run(&mut cx, input{});",
        if retries { ".clone()" } else { "" }
    );
    if can_set_status {
        let _ = writeln!(
            w,
            "{pad}        let result = match cx._status_err {{\n{pad}            Some(e) => Err(Error::Db(e)),\n{pad}            None => result,\n{pad}        }};"
        );
    }
    if can_set_retry_after {
        let _ = writeln!(
            w,
            "{pad}        let result = match cx._retry_after_err {{\n{pad}            Some(e) => Err(Error::Db(e)),\n{pad}            None => result,\n{pad}        }};"
        );
    }
    if http {
        // A request that was refused fails the call, whatever the body made of it.
        let _ = writeln!(
            w,
            "{pad}        let (http_sent, http_refused, {}) = cx.http.finish();\n{pad}        let result = match http_refused {{\n{pad}            Some(e) => Err(Error::Db(e)),\n{pad}            None => result,\n{pad}        }};",
            if retries { "memo" } else { "_" }
        );
        if retries {
            let _ = writeln!(w, "{pad}        http_memo = memo;");
        }
    }
    let has_steps = !s.steps.is_empty();
    let keep_job_output = s.kind == Kind::Job && !s.output.is_empty();
    let bump_writes = if app.external_migrations && !s.writes.is_empty() {
        let names: Vec<String> = s.writes.iter().map(|t| lit(t)).collect();
        format!("::kumi_rt::cache::bump_tables_static(&[{}]); ", names.join(", "))
    } else {
        String::new()
    };
    if direct_call {
        if late {
            let _ = writeln!(
                w,
                "{pad}        match result {{\n{pad}            Ok(o) => match tx.borrow_mut().ensure_open() {{\n{pad}                Ok(()) => Ok(o),\n{pad}                Err(e) => Err(Error::Db(e)),\n{pad}            }},\n{pad}            Err(e) => Err(e),\n{pad}        }}\n{pad}        }};"
            );
        }
        if no_tx {
            let _ = writeln!(w, "        result\n    }}\n");
        } else if retries {
            let _ = writeln!(
                w,
                "            let error = match result {{\n                Ok(o) => match env.conn.commit() {{\n                    Ok(()) => {{ {bump_writes}return Ok(o); }}\n                    Err(e) => Error::Db(e),\n                }},\n                Err(e) => e,\n            }};\n            let _ = env.conn.rollback();\n            if ::kumi_rt::run::retry_call(&mut *env.conn, match &error {{ Error::Db(e) => Some(e), _ => None }}, &mut attempt) {{\n                continue;\n            }}\n            return Err(error);\n        }}\n    }}\n"
            );
        } else {
            let _ = writeln!(
                w,
                "        match result {{\n            Ok(o) => match env.conn.commit() {{\n                Ok(()) => {{ {bump_writes}Ok(o) }}\n                Err(e) => {{\n                    let _ = env.conn.rollback();\n                    Err(Error::Db(e))\n                }}\n            }},\n            Err(e) => {{\n                let _ = env.conn.rollback();\n                Err(e)\n            }}\n        }}\n    }}\n"
            );
        }
    } else {
        if !s.jobs.is_empty() {
            let _ = writeln!(w, "{pad}        let (__kumi_jobs, __kumi_cancelled_jobs) = cx.jobs.into_parts();");
        }
        let _ = writeln!(
            w,
            "{pad}        let {}effects = Effects {{ mails: {}, jobs: {}, cancelled_jobs: {}, session: {}, cookies: {}, http: {}, sessions_ended: {}, files_kept: {}, files_forgotten: {}, status: {}, retry_after: {}, next_step: {}, job_output: {} }};",
            if has_steps { "mut " } else { "" },
            if s.mail { "cx.mail.sent" } else { "Vec::new()" },
            if s.jobs.is_empty() { "Vec::new()" } else { "__kumi_jobs" },
            if s.jobs.is_empty() { "Vec::new()" } else { "__kumi_cancelled_jobs" },
            if s.session { "cx.session.change" } else { "None" },
            if !s.cookies.is_empty() && s.kind == Kind::Action { "cx.cookies.into_changes()" } else { "Vec::new()" },
            if http { "http_sent" } else { "Vec::new()" },
            if s.session { "cx.session.ended" } else { "Vec::new()" },
            if s.files { "cx.files.kept" } else { "Vec::new()" },
            if s.files { "cx.files.forgotten" } else { "Vec::new()" },
            if can_set_status { "cx._status" } else { "None" },
            if can_set_retry_after { "cx._retry_after" } else { "None" },
            if has_steps { "cx.steps.next" } else { "None" },
            if keep_job_output { "if env.job.is_some() { result.as_ref().ok().map(to_json) } else { None }" } else { "None" }
        );
        if has_steps {
            let _ = writeln!(
                w,
                "{pad}        if env.job.is_some() {{\n{pad}            if let Some((ref __kumi_next_step, __kumi_next_delay)) = effects.next_step {{\n{pad}                if let Some(__kumi_cont) = ::kumi_rt::run::continuation_job(SCRIPT, __kumi_next_step, __kumi_next_delay) {{\n{pad}                    effects.jobs.push(__kumi_cont);\n{pad}                }}\n{pad}            }}\n{pad}        }}"
            );
        }
        if !s.cookies.is_empty() && s.kind != Kind::Action {
            let names: Vec<String> = s.cookies.iter().map(|n| lit(n)).collect();
            let _ = writeln!(w, "{pad}        let __kumi_cookies = ::kumi_rt::run::Cookies::new(&[{}], env.cookies);", names.join(", "));
        }
        if late {
            // A body that ran no query opened nothing: what it queued still needs a transaction.
            let _ = writeln!(
                w,
                "{pad}        let result = match result {{\n{pad}            Ok(o) => match tx.borrow_mut().ensure_open() {{\n{pad}                Ok(()) => Ok(o),\n{pad}                Err(e) => Err(Error::Db(e)),\n{pad}            }},\n{pad}            Err(e) => Err(e),\n{pad}        }};\n{pad}        (result, effects)\n{pad}        }};"
            );
        }
        let err_effects_fields = |keep_jobs_expr: Option<&str>| -> String {
            let mut fields = Vec::new();
            if let Some(j) = keep_jobs_expr {
                fields.push(format!("jobs: {j}"));
            }
            if http {
                fields.push("http: effects.http.into_iter().filter(|r| !r.later).collect()".to_string());
            }
            if can_set_retry_after {
                fields.push("retry_after: effects.retry_after".to_string());
            }
            fields.join(", ")
        };
        let build_err_expr = |err_var: &str, with_keep: bool| -> String {
            let plain_fields = err_effects_fields(None);
            let plain = if plain_fields.is_empty() {
                format!("fail({err_var})")
            } else {
                format!("Outcome {{ result: Err({err_var}), effects: Effects {{ {plain_fields}, ..Effects::default() }} }}")
            };
            if with_keep && any_keep_jobs {
                let kept_fields = err_effects_fields(Some("effects.jobs"));
                format!(
                    "if {err_var}.keep_jobs() && !effects.jobs.is_empty() {{ match ::kumi_rt::run::flush_jobs_only(env, &effects.jobs) {{ Ok(()) => Outcome {{ result: Err({err_var}), effects: Effects {{ {kept_fields}, ..Effects::default() }} }}, Err(db_e) => fail(Error::Db(db_e)) }} }} else {{ {plain} }}"
                )
            } else {
                plain
            }
        };
        if no_tx {
            let err_arm = build_err_expr("e", false);
            let _ = writeln!(
                w,
                "        match result {{\n            Ok(o) => Outcome {{ result: Ok(o), effects }},\n            Err(e) => {err_arm},\n        }}\n    }}\n"
            );
        } else if retries {
            let fail_ret = format!("return {};", build_err_expr("error", true));
            let _ = writeln!(
                w,
                "            let error = match result {{\n                Ok(o) => match ::kumi_rt::run::finish(env, &effects) {{\n                    Ok(()) => {{ {bump_writes}return Outcome {{ result: Ok(o), effects }}; }}\n                    Err(e) => Error::Db(e),\n                }},\n                Err(e) => e,\n            }};\n            let _ = env.conn.rollback();\n            if ::kumi_rt::run::retry_call(&mut *env.conn, match &error {{ Error::Db(e) => Some(e), _ => None }}, &mut attempt) {{\n                continue;\n            }}\n            {fail_ret}\n        }}\n    }}\n"
            );
        } else {
            let err_arm = build_err_expr("e", true);
            let _ = writeln!(
                w,
                "        match result {{\n            Ok(o) => match ::kumi_rt::run::finish(env, &effects) {{\n                Ok(()) => {{ {bump_writes}Outcome {{ result: Ok(o), effects }} }}\n                Err(e) => {{\n                    let _ = env.conn.rollback();\n                    fail(Error::Db(e))\n                }}\n            }},\n            Err(e) => {{\n                let _ = env.conn.rollback();\n                {err_arm}\n            }}\n        }}\n    }}\n"
            );
        }
    }

    // to_json
    // Room for the whole answer up front, from the shape of the output: growing a string a
    // few bytes at a time copies it again and again.
    let mut room = String::from("16");
    for f in &s.output {
        let wide = |q: &str| 32 * cols_of(s, q).len().max(1);
        match &f.ty {
            OutTy::Scalar(..) => room.push_str(" + 48"),
            OutTy::List(_) => room.push_str(&format!(" + o.{}.len() * 16", f.name)),
            OutTy::Row(q) | OutTy::OptRow(q) => room.push_str(&format!(" + {}", wide(q))),
            OutTy::Rows(q) => room.push_str(&format!(" + o.{}.len() * {}", f.name, wide(q))),
            OutTy::Obj(..) => room.push_str(" + 128"),
            OutTy::Objs(_) => room.push_str(&format!(" + o.{}.len() * 96", f.name)),
        }
    }
    let _ = writeln!(
        w,
        "{}    pub fn to_json(o: &Output) -> String {{\n        let mut out = String::with_capacity({room});\n        out.push('{{');\n        let s = &mut out;",
        if slim { "    #[inline(never)]\n" } else { "" }
    );
    if s.output.is_empty() {
        let _ = writeln!(w, "        let _ = o;");
    }
    if s.omit_none {
        let _ = writeln!(w, "        let mut first = true;");
        for f in &s.output {
            let n = &f.name;
            let key = lit(&format!("\"{}\":", f.wire_name()));
            match &f.ty {
                OutTy::Scalar(ty, true) => {
                    let v_expr = if matches!(ty, Ty::Int | Ty::Float | Ty::Bool) { "*v" } else { "v" };
                    let inner = json_scalar(*ty, false, v_expr);
                    let _ = writeln!(
                        w,
                        "        if let Some(ref v) = o.{n} {{\n            if !first {{ s.push(','); }} first = false;\n            s.push_str({key});\n            {inner}\n        }}"
                    );
                }
                OutTy::OptRow(_) => {
                    let _ = writeln!(
                        w,
                        "        if let Some(ref r) = o.{n} {{\n            if !first {{ s.push(','); }} first = false;\n            s.push_str({key});\n            r.json(s);\n        }}"
                    );
                }
                OutTy::Obj(_, true) => {
                    let _ = writeln!(
                        w,
                        "        if let Some(ref r) = o.{n} {{\n            if !first {{ s.push(','); }} first = false;\n            s.push_str({key});\n            r.json_omit_none(s);\n        }}"
                    );
                }
                OutTy::Scalar(ty, false) => {
                    let _ = writeln!(
                        w,
                        "        if !first {{ s.push(','); }} first = false;\n        s.push_str({key});\n        {}",
                        json_scalar(*ty, false, &format!("o.{n}"))
                    );
                }
                OutTy::List(item) => {
                    let _ = writeln!(
                        w,
                        "        if !first {{ s.push(','); }} first = false;\n        s.push_str({key});\n        {}",
                        json_list(*item, &format!("&o.{n}"))
                    );
                }
                OutTy::Row(_) => {
                    let _ = writeln!(w, "        if !first {{ s.push(','); }} first = false;\n        s.push_str({key});\n        o.{n}.json(s);");
                }
                OutTy::Obj(_, false) => {
                    let _ = writeln!(w, "        if !first {{ s.push(','); }} first = false;\n        s.push_str({key});\n        o.{n}.json_omit_none(s);");
                }
                OutTy::Rows(_) => {
                    let _ = writeln!(
                        w,
                        "        if !first {{ s.push(','); }} first = false;\n        s.push_str({key});\n        s.push('[');\n        for (i, r) in o.{n}.iter().enumerate() {{\n            if i > 0 {{\n                s.push(',');\n            }}\n            r.json(s);\n        }}\n        s.push(']');"
                    );
                }
                OutTy::Objs(_) => {
                    let _ = writeln!(
                        w,
                        "        if !first {{ s.push(','); }} first = false;\n        s.push_str({key});\n        s.push('[');\n        for (i, r) in o.{n}.iter().enumerate() {{\n            if i > 0 {{\n                s.push(',');\n            }}\n            r.json_omit_none(s);\n        }}\n        s.push(']');"
                    );
                }
            }
        }
        let _ = writeln!(w, "        let _ = first;");
    } else {
        for (i, f) in s.output.iter().enumerate() {
            let _ = writeln!(w, "        s.push_str({});", lit(&format!("{}\"{}\":", if i > 0 { "," } else { "" }, f.wire_name())));
            let n = &f.name;
            match &f.ty {
                OutTy::Scalar(ty, opt) => {
                    let _ = writeln!(w, "        {}", json_scalar(*ty, *opt, &format!("o.{n}")));
                }
                OutTy::List(item) => {
                    let _ = writeln!(w, "        {}", json_list(*item, &format!("&o.{n}")));
                }
                OutTy::Row(_) | OutTy::Obj(_, false) => {
                    let _ = writeln!(w, "        o.{n}.json(s);");
                }
                OutTy::OptRow(_) | OutTy::Obj(_, true) => {
                    let _ = writeln!(w, "        match &o.{n} {{\n            Some(r) => r.json(s),\n            None => s.push_str(\"null\"),\n        }}");
                }
                OutTy::Rows(_) | OutTy::Objs(_) => {
                    let _ = writeln!(
                        w,
                        "        s.push('[');\n        for (i, r) in o.{n}.iter().enumerate() {{\n            if i > 0 {{\n                s.push(',');\n            }}\n            r.json(s);\n        }}\n        s.push(']');"
                    );
                }
            }
        }
    }
    let _ = writeln!(w, "        s.push('}}');\n        out\n    }}\n");

    // render (pages)
    if s.kind == Kind::Page && s.file_out.is_none() && s.redirect.is_none() && !s.json_page {
        // A layout with tags of its own is compiled like a view, around the view's HTML.
        let own = layout_template(app, s);
        let (mut pre, mut post) = if own.is_some() { (String::new(), String::new()) } else { layout_parts(app, s) };
        let css_link = css_link(app, s);
        if own.is_none()
            && let Some(link) = &css_link
        {
            pre = inject_head(&pre, link);
        }
        let live_script = "<script src=\"/_kumi/live.js\" defer></script>";
        let ui_script = if app.ui_nav { "<script src=\"/_kumi/ui.js\" defer data-nav=\"\"></script>" } else { "<script src=\"/_kumi/ui.js\" defer></script>" };
        let has_ui = uses_ui(app, s);
        let mut scripts = String::new();
        if !s.words.is_empty() {
            scripts.push_str(&words_script(&s.words));
        }
        if s.live {
            scripts.push_str(live_script);
        }
        if has_ui {
            scripts.push_str(ui_script);
        }
        if s.live {
            // The region to refresh is the element marked data-live. With a layout and no
            // mark, it is the whole view.
            let marked = s.view.as_deref().is_some_and(|v| v.contains("data-live"));
            let view_file = s.file.replace("spec.toml", "view.html");
            if !marked && s.layout.is_none() {
                d.fix(
                    "E017",
                    &view_file,
                    "a live page without a layout must mark the part to refresh",
                    "add the attribute data-live to one element in view.html, for example <main data-live>",
                );
            }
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
        let mut scope: Scope = s
            .output
            .iter()
            .map(|f| {
                let ty = match &f.ty {
                    OutTy::Scalar(ty, opt) => TTy::Scalar(*ty, *opt),
                    OutTy::Row(q) => TTy::Row(cols_of(s, q).to_vec()),
                    OutTy::OptRow(q) => TTy::OptRow(cols_of(s, q).to_vec()),
                    OutTy::Rows(q) => TTy::Rows(cols_of(s, q).to_vec()),
                    OutTy::List(item) => TTy::List(*item),
                    // A view reads both scalar fields and nested lists/objects of declared types.
                    OutTy::Obj(name, false) => TTy::Object(obj_tty(s, name, 6)),
                    OutTy::Obj(name, true) => TTy::OptObject(obj_tty(s, name, 6)),
                    OutTy::Objs(name) => TTy::Objects(obj_tty(s, name, 6)),
                };
                (f.name.clone(), format!("o.{}", f.name), ty)
            })
            .collect();
        let title_scope = scope.clone();
        // A page that holds a form also sees what was typed into it and why a post failed.
        let forms = form_fields(app, s);
        if let Some(fields) = &forms {
            scope.extend(tmpl::form_scope(fields));
        }
        let route_path = route_path_str(s);
        let _ = writeln!(w, "    pub const ROUTE_PATH: &str = {};", lit(&route_path));
        const AT: &str = "pub fn render_at(o: &Output, actor: Option<&Actor>, form: &::kumi_rt::http::FormState, path: &str, query: &str) -> String {\n        let mut s = String::with_capacity(4096);\n        let _ = (o, &actor, form, path, query);";
        const WITH_FROM_AT: &str = "    pub fn render_with(o: &Output, actor: Option<&Actor>, form: &::kumi_rt::http::FormState) -> String {\n        render_at(o, actor, form, ROUTE_PATH, \"\")\n    }\n";
        const PLAIN: &str = "    /// The page as someone who is not signed in sees it, with no form posted.\n    pub fn render(o: &Output) -> String {\n        render_with(o, None, ::kumi_rt::http::FormState::none())\n    }\n";
        let mut code = String::new();
        let view_file = s.file.replace("spec.toml", "view.html");
        let cx = tmpl::Cx::new(&app.partials);
        match tmpl::parse(s.view.as_deref().unwrap_or("")).and_then(|nodes| tmpl::compile_in(&cx, &nodes, &mut scope, &mut code, 2)) {
            Ok(()) => {}
            Err(e) => {
                // A view that names a form's state names the action to point at this page.
                let actions: Vec<&str> = app.specs.iter().filter(|a| a.kind == Kind::Action && a.shard == s.shard).map(|a| a.id.as_str()).collect();
                let fix = tmpl::view_fix(&e, &s.id, &actions);
                d.fix("E020", &view_file, e, fix)
            }
        }
        // A title with tags is compiled like the view, against the same output, and checked
        // whether or not a layout shows it.
        let mut title_code = String::new();
        if tmpl::has_tags(&s.title)
            && let Err(e) = tmpl::compile_title(&s.title, &mut title_scope.clone(), &mut title_code, 3)
        {
            d.fix(
                "E020",
                &s.file,
                format!("title: {}", e.strip_prefix("line 1: ").unwrap_or(&e)),
                format!(
                    "a title is text with the tags of view.html; here it can print {}. Compute anything else in body.rs and add it to [output]",
                    tmpl::printable(&title_scope)
                ),
            );
        }
        let mut head_code = String::new();
        if let Some(head_src) = &s.head {
            let head_file = s.file.replace("spec.toml", "head.html");
            let head_cx = tmpl::Cx::new(&app.partials);
            if let Err(e) = tmpl::parse(head_src).and_then(|nodes| tmpl::compile_in(&head_cx, &nodes, &mut title_scope.clone(), &mut head_code, 3)) {
                d.fix("E020", &head_file, e, format!("fix that line of head.html; it can print {}", tmpl::printable(&title_scope)));
            }
        }
        let has_head_file = s.head.is_some();
        let emit_auto_head = |w: &mut String, explicit_in_layout: bool| {
            if has_head_file && !explicit_in_layout {
                let _ = writeln!(
                    w,
                    "        if !head.is_empty() {{\n            if let Some(__at) = s.to_ascii_lowercase().find(\"</head>\") {{\n                s.insert_str(__at, &head);\n            }} else {{\n                s.insert_str(0, &head);\n            }}\n        }}"
                );
            }
        };
        let titled = tmpl::has_tags(&s.title) && (pre.contains(TITLE_MARK) || post.contains(TITLE_MARK));
        let shows_actor = layout_shows_actor(app, s);
        let emit_island = |w: &mut String| {
            if let Some(href) = &s.island_href {
                let assets_tag = if s.island_assets.is_empty() {
                    String::new()
                } else {
                    format!("<script type=\"application/json\" id=\"kumi-island-assets\">{}</script>", crate::islands::assets_json(&s.island_assets))
                };
                let _ = writeln!(
                    w,
                    "        {{\n            let __props = to_json(o).replace(\"</\", \"<\\\\/\").replace(\"<!\", \"\\\\u003c!\");\n            let mut __island = String::with_capacity(__props.len() + {});\n            __island.push_str(\"<script type=\\\"application/json\\\" id=\\\"kumi-island-props\\\">\");\n            __island.push_str(&__props);\n            __island.push_str(\"</script>\");\n            __island.push_str({});\n            __island.push_str(\"<script type=\\\"module\\\" src=\\\"\");\n            __island.push_str({});\n            __island.push_str(\"\\\"></script>\");\n            if let Some(__at) = s.rfind(\"</body>\") {{\n                s.insert_str(__at, &__island);\n            }} else {{\n                s.push_str(&__island);\n            }}\n        }}",
                    href.len() + assets_tag.len() + 128,
                    lit(&assets_tag),
                    lit(href),
                );
            }
        };
        if let Some(src) = own {
            // The live/ui scripts go where the cut-in-two layout gets them: before the closing body tag.
            let src = match &css_link {
                Some(link) => inject_head(src, link),
                None => src.clone(),
            };
            let src = match (!scripts.is_empty(), src.rfind("</body>")) {
                (false, _) => src,
                (true, Some(at)) => format!("{}{scripts}{}", &src[..at], &src[at..]),
                (true, None) => format!("{src}{scripts}"),
            };
            let mut shell = String::new();
            let page_fields: Vec<(String, String, TTy)> = s
                .output
                .iter()
                .filter_map(|f| match &f.ty {
                    OutTy::Scalar(ty, opt) => Some((f.name.clone(), format!("o.{}", f.name), TTy::Scalar(*ty, *opt))),
                    _ => None,
                })
                .collect();
            match tmpl::compile_layout_for(&src, &app.partials, Some(page_fields), &mut shell, 2) {
                Ok(_) => {}
                Err(e) => d.fix("E020", &format!("layouts/{}.html", s.layout.as_deref().unwrap_or("")), e, tmpl::LAYOUT_FIX),
            }
            let _ = writeln!(
                w,
                "    /// view.html inside its layout, which is a template of its own: it may show who is signed in and the current path.\n    {AT}"
            );
            // `pre` and `post` hold the live wrapper here and nothing else.
            push_shell(w, &pre, false);
            w.push_str(&code);
            push_shell(w, &post, false);
            let _ = writeln!(w, "        let content = s;");
            if tmpl::has_tags(&s.title) {
                let _ = writeln!(w, "        let title = {{\n            let mut s = String::new();");
                w.push_str(&title_code);
                let _ = writeln!(w, "            s\n        }};");
            } else {
                let mut title = String::new();
                kumi_rt::fmt::esc(&mut title, &s.title);
                let _ = writeln!(w, "        let title: &str = {};", lit(&title));
            }
            let layout_has_head = src.contains("{{ head }}");
            let _ = writeln!(w, "        let _ = &title;");
            if has_head_file {
                let _ = writeln!(w, "        let head = {{\n            let mut s = String::new();");
                w.push_str(&head_code);
                let _ = writeln!(w, "            s\n        }};");
            } else {
                let _ = writeln!(w, "        let head: &str = \"\";");
            }
            let _ = writeln!(w, "        let _ = &head;\n        let mut s = String::with_capacity(content.len() + 2048);");
            w.push_str(&shell);
            emit_auto_head(w, layout_has_head);
            if forms.is_some() {
                let _ = writeln!(
                    w,
                    "        if !form.anchor().is_empty() {{\n            let mut tag = String::from(\"<meta name=\\\"kumi-anchor\\\" content=\\\"\");\n            kumi_rt::fmt::esc(&mut tag, form.anchor());\n            tag.push_str(\"\\\">\");\n            if let Some(at) = s.to_ascii_lowercase().find(\"</head>\") {{\n                s.insert_str(at, &tag);\n            }} else {{\n                s.insert_str(0, &tag);\n            }}\n        }}"
                );
            }
            emit_island(w);
            let _ = writeln!(w, "        s\n    }}\n");
            let _ = writeln!(w, "{WITH_FROM_AT}{PLAIN}");
        }
        let _ = writeln!(
            w,
            "    /// True when the page's layout shows who is signed in: its render belongs to one caller.\n    pub const SHOWS_ACTOR: bool = {shows_actor};\n"
        );
        if own.is_none() {
            let cap = pre.len() + post.len() + if code.contains("for ") { 4096 } else { 512 };
            if forms.is_some() {
                let _ = writeln!(
                    w,
                    "    /// view.html, compiled, with the state of the forms it holds.\n{}    pub fn render_with(o: &Output, actor: Option<&Actor>, form: &::kumi_rt::http::FormState) -> String {{\n        let mut s = String::with_capacity({cap});\n        let _ = (o, &actor, form);",
                    if slim { "    #[inline(never)]\n" } else { "" }
                );
            } else {
                let _ = writeln!(
                    w,
                    "    /// view.html, compiled.\n{}    pub fn render(o: &Output) -> String {{\n        let mut s = String::with_capacity({cap});\n        let _ = o;",
                    if slim { "    #[inline(never)]\n" } else { "" }
                );
            }
            if titled {
                let _ = writeln!(w, "        // The spec's title, from this output.\n        let title = {{\n            let mut s = String::new();");
                w.push_str(&title_code);
                let _ = writeln!(w, "            s\n        }};");
            }
            if has_head_file {
                let _ = writeln!(w, "        let head = {{\n            let mut s = String::new();");
                w.push_str(&head_code);
                let _ = writeln!(w, "            s\n        }};");
            }
            push_shell(w, &pre, titled);
            w.push_str(&code);
            push_shell(w, &post, titled);
            emit_auto_head(w, false);
            if forms.is_some() {
                let _ = writeln!(
                    w,
                    "        if !form.anchor().is_empty() {{\n            let mut tag = String::from(\"<meta name=\\\"kumi-anchor\\\" content=\\\"\");\n            kumi_rt::fmt::esc(&mut tag, form.anchor());\n            tag.push_str(\"\\\">\");\n            if let Some(at) = s.to_ascii_lowercase().find(\"</head>\") {{\n                s.insert_str(at, &tag);\n            }} else {{\n                s.insert_str(0, &tag);\n            }}\n        }}"
                );
            }
            emit_island(w);
            let _ = writeln!(w, "        s\n    }}\n");
            if forms.is_some() {
                let _ = writeln!(w, "{PLAIN}");
            }
        }
    }

    // handle / run_job / topics
    // Emit a single cold out-of-line error response helper per non-job script so LLVM does not
    // duplicate `Resp::fail_page` + `Error::message` + unwind pads across 3+ branches in `handle`.
    if s.kind != Kind::Job {
        let fail_body = if any_json_err {
            "if e.is_raw_json() { Resp::fail_json(e.status(), e.code(), e.detail().unwrap_or(\"\"), html, req.header(\"referer\"), crate::ERROR_PAGE) } else { Resp::fail_page(e.status(), e.code(), &e.message(), e.detail(), html, req.header(\"referer\"), crate::ERROR_PAGE) }"
        } else {
            "Resp::fail_page(e.status(), e.code(), &e.message(), e.detail(), html, req.header(\"referer\"), crate::ERROR_PAGE)"
        };
        let mut fh = String::from(
            "    #[cold]\n    #[inline(never)]\n    fn fail_handled(e: Error, html: bool, req: &Req, queued: bool, retry_override: Option<u32>) -> Handled {\n        if let Error::Db(d) = &e {\n            ::kumi_rt::log::script_error(\"database\", SCRIPT, &d.0);\n        }\n",
        );
        if has_redirect_err(s) {
            fh.push_str("        if let Error::Redirect(to) = &e {\n            return Handled { resp: Resp::redirect_safe(303, to), session: None, cookies: Vec::new(), queued, code: Some(e.code()) };\n        }\n");
        }
        if let Some(l) = login {
            let _ = writeln!(
                fh,
                "        if html && e == Error::Unauthorized {{\n            return Handled {{ resp: Resp::login_redirect({}, req), session: None, cookies: Vec::new(), queued, code: Some(e.code()) }};\n        }}",
                lit(l)
            );
        }
        let _ = writeln!(
            fh,
            "        let mut resp = {fail_body};\n        if let Some(secs) = retry_override.or_else(|| e.retry_after()) {{\n            let mut __s = String::new();\n            ::kumi_rt::json::int_into(&mut __s, secs as i64);\n            resp.headers.push((\"retry-after\".into(), __s));\n        }}\n        Handled {{ resp, session: None, cookies: Vec::new(), queued, code: Some(e.code()) }}\n    }}\n"
        );
        w.push_str(&fh);
    }
    let err_arm = {
        let mut a = String::from("            Err(e) => {\n");
        // A form post that was refused for what it holds shows its form again.
        if form_page(app, s).is_some() {
            let declared: String =
                s.errors.iter().map(|(n, _)| if has_payload(n) { format!(" | Error::{}(_)", camel(n)) } else { format!(" | Error::{}", camel(n)) }).collect();
            let q_expr = if direct_call { "false" } else { "queued" };
            let _ = writeln!(
                a,
                "                if html && matches!(e, Error::Invalid(_){declared}) {{\n                    if let Some(resp) = form_again(env, &fields, caller, &e) {{\n                        return Handled {{ resp, session: None, cookies: Vec::new(), queued: {q_expr}, code: Some(e.code()) }};\n                    }}\n                }}"
            );
        }
        if direct_call {
            a.push_str("                fail_handled(e, html, req, false, None)\n            }\n");
        } else {
            a.push_str("                fail_handled(e, html, req, queued, out.effects.retry_after)\n            }\n");
        }
        a
    };
    let emit_form_again = |w: &mut String| -> (&'static str, &'static str) {
        match form_page(app, s) {
            Some(page) => {
                // A secret is not given back to the form: what was typed into it is gone.
                let names: Vec<String> = s.input.iter().filter(|f| !f.secret).map(|f| lit(f.wire_name())).collect();
                let (live_src_build, live_patch) = if page.live {
                    let mut build = String::from("        let mut __live_src = String::new();\n");
                    if page.path.is_empty() {
                        build.push_str("        __live_src.push('/');\n");
                    } else {
                        for seg in &page.path {
                            match seg {
                                Seg::Lit(part) => {
                                    let _ = writeln!(build, "        __live_src.push_str({});", lit(&format!("/{part}")));
                                }
                                Seg::Param(name) => {
                                    let _ = writeln!(
                                        build,
                                        "        __live_src.push('/');\n        __live_src.push_str(&::kumi_rt::fmt::url_encode(&input.{name}.to_string()));"
                                    );
                                }
                            }
                        }
                    }
                    let patch = "        if let Some(pos) = html.find(\"<script src=\\\"/_kumi/live.js\\\"\") {\n            let mut attr = String::from(\" data-live-hold data-live-src=\\\"\");\n            ::kumi_rt::fmt::esc(&mut attr, &__live_src);\n            attr.push('\"');\n            html.insert_str(pos + \"<script src=\\\"/_kumi/live.js\\\"\".len(), &attr);\n        }\n";
                    (build, patch)
                } else {
                    (String::new(), "")
                };
                let mut_kw = if page.live { "mut " } else { "" };
                let _ = writeln!(
                    w,
                    "    /// The page that holds this action's form, shown again with what was typed and why it was\n    /// refused. `None` when the page itself does not render for this caller.\n    fn form_again(env: &mut Env, fields: &Fields<'_>, actor: Option<Actor>, e: &Error) -> Option<Resp> {{\n        let input = super::super::{0}::parse(fields).ok()?;\n{4}        let shown = actor.clone();\n        let o = super::super::{0}::call(env, actor, input).result.ok()?;\n        let form = ::kumi_rt::http::FormState::failed(fields.typed(&[{1}]), e.detail(), &e.message()).with_context({2}, {3});\n        let {6}html = super::super::{0}::render_with(&o, shown.as_ref(), &form);\n{5}        Some(Resp::html(e.status(), html))\n    }}\n",
                    page.name,
                    names.join(", "),
                    lit(&s.id),
                    lit(s.form_anchor.as_deref().unwrap_or("")),
                    live_src_build,
                    live_patch,
                    mut_kw
                );
                (
                    "                if html {\n                    if let Some(resp) = form_again(env, &fields, actor, &e) {\n                        return Handled { resp, session: None, cookies: Vec::new(), queued: false, code: Some(e.code()) };\n                    }\n                }\n",
                    "        let caller = actor.clone();\n",
                )
            }
            None => ("", ""),
        }
    };
    let actor_guard = {
        let mut g = String::new();
        let unauth_block = "        if actor.is_none() {\n            return fail_handled(Error::Unauthorized, html, req, false, None);\n        }\n";
        match (&s.actor, s.kind) {
            (_, Kind::Job) | (ActorRule::Public, _) => {}
            (ActorRule::User, _) => g.push_str(unauth_block),
            (ActorRule::Key, _) => {
                // Signing in would not help a browser here: both answers are plain ones.
                g.push_str("        match &actor {\n            None => return fail_handled(Error::Unauthorized, false, req, false, None),\n            Some(a) if !a.by_key => return fail_handled(Error::Forbidden, html, req, false, None),\n            _ => {}\n        }\n");
            }
            (ActorRule::Roles(roles), _) => {
                g.push_str(unauth_block);
                let none: Vec<String> = roles.iter().map(|r| format!("__a.role != {}", lit(r))).collect();
                let _ = writeln!(
                    g,
                    "        if let Some(ref __a) = actor && ({}) {{\n            return fail_handled(Error::Forbidden, html, req, false, None);\n        }}",
                    none.join(" && ")
                );
            }
        }
        g
    };
    let (call_head, ok_tail) = if direct_call {
        ("        match call(env, actor, input) {", "session: None, cookies: Vec::new(), queued: false, code: None")
    } else {
        (
            "        let out = call(env, actor, input);\n        let queued = out.effects.queued();\n        match out.result {",
            "session: out.effects.session, cookies: out.effects.cookies, queued, code: None",
        )
    };
    let page_ok_tail =
        if direct_call { "session: None, cookies: Vec::new(), queued: false, code: None" } else { "session: None, cookies: Vec::new(), queued, code: None" };
    match s.kind {
        // A script that answers a file: the call is any call, and the answer is the file,
        // under the headers every file goes out with (`files::answer`). A file action with
        // `form` re-renders its form page on refusal just like a normal action.
        Kind::Action | Kind::Page if s.file_out.is_some() => {
            let (again, caller) = emit_form_again(w);
            let _ = writeln!(
                w,
                "    pub fn handle(env: &mut Env, req: &Req, actor: Option<Actor>) -> Handled {{\n        let html = req.wants_html();\n{actor_guard}        let fields = match Fields::from_req(req) {{\n            Ok(f) => f,\n            Err(e) => return ::kumi_rt::server::unreadable(req, &e, html, crate::ERROR_PAGE),\n        }};\n        let input = match parse(&fields) {{\n            Ok(i) => i,\n            Err(e) => {{\n{again}                return fail_handled(e, html, req, false, None);\n            }}\n        }};\n{caller}{call_head}\n            Ok(o) => {{\n                env.conn.finish_db();\n                Handled {{ resp: ::kumi_rt::files::answer(SCRIPT, &ANSWERS, o.file), {ok_tail} }}\n            }}\n{err_arm}        }}\n    }}\n"
            );
        }
        Kind::Job => {
            let _ = writeln!(
                w,
                "    /// Run from the queue with a JSON payload.\n    pub fn run_job(env: &mut Env, payload: &str) -> Result<(), String> {{\n        let input = Fields::from_json(payload).map_err(Error::Invalid).and_then(|f| parse(&f)).map_err(|e| format!(\"{{}} {{}}\", e.code(), e.detail().unwrap_or(\"\")))?;\n        match call(env, None, input).result {{\n            Ok(_) => Ok(()),\n            Err(Error::Db(d)) => Err(format!(\"internal: {{d}}\")),\n            Err(e) => Err(format!(\"{{}} {{}}\", e.code(), e.detail().unwrap_or(\"\"))),\n        }}\n    }}\n"
            );
        }
        Kind::Action => {
            let redirect_resp = match &s.redirect {
                // No page named: back to where the form was, when that is this app (`http::back`).
                None => "Resp::redirect(&::kumi_rt::http::back(req))".to_string(),
                Some(r) if r.back => format!("Resp::redirect_safe({}, &::kumi_rt::http::back_or(req, &{}))", r.status, redirect_target_expr(s, &r.to)),
                Some(r) => format!("Resp::redirect_safe({}, &{})", r.status, redirect_target_expr(s, &r.to)),
            };
            // With a `form`, a refused post renders the form's page again: it runs like any
            // call of that page, from the fields of this request, after this call rolled back.
            let (again, caller) = emit_form_again(w);
            let save_in = if redirect_uses_input(s) { "        let _redir_in = input.clone();\n" } else { "" };
            let ok_json = if direct_call || !can_set_status {
                if s.success_status == 204 {
                    "{ let _ = &o; Resp::json(204, String::new()) }".to_string()
                } else {
                    format!("Resp::json({}, to_json(&o))", s.success_status)
                }
            } else {
                format!(
                    "{{ let st = out.effects.status.unwrap_or({}); if st == 204 {{ let _ = &o; Resp::json(204, String::new()) }} else {{ Resp::json(st, to_json(&o)) }} }}",
                    s.success_status
                )
            };
            let _ = writeln!(
                w,
                "    pub fn handle(env: &mut Env, req: &Req, actor: Option<Actor>) -> Handled {{\n        let html = req.wants_html();\n{actor_guard}        let fields = match Fields::from_req(req) {{\n            Ok(f) => f,\n            Err(e) => return ::kumi_rt::server::unreadable(req, &e, html, crate::ERROR_PAGE),\n        }};\n        let input = match parse(&fields) {{\n            Ok(i) => i,\n            Err(e) => {{\n{again}                return fail_handled(e, html, req, false, None);\n            }}\n        }};\n{caller}{save_in}{call_head}\n            Ok(o) => {{\n                env.conn.finish_db();\n                let resp = if html {{ {redirect_resp} }} else {{ {ok_json} }};\n                Handled {{ resp, {ok_tail} }}\n            }}\n{err_arm}        }}\n    }}\n"
            );
        }
        Kind::Page => {
            let read_input = if s.input.is_empty() {
                "        let input = if req.query.is_empty() && req.body.is_empty() {\n            Input {}\n        } else {\n            let fields = match Fields::from_req(req) {\n                Ok(f) => f,\n                Err(e) => return ::kumi_rt::server::unreadable(req, &e, html, crate::ERROR_PAGE),\n            };\n            match parse(&fields) {\n                Ok(i) => i,\n                Err(e) => return fail_handled(e, html, req, false, None),\n            }\n        };"
            } else {
                "        let fields = match Fields::from_req(req) {\n            Ok(f) => f,\n            Err(e) => return ::kumi_rt::server::unreadable(req, &e, html, crate::ERROR_PAGE),\n        };\n        let input = match parse(&fields) {\n            Ok(i) => i,\n            Err(e) => return fail_handled(e, html, req, false, None),\n        };"
            };
            if let Some(r) = &s.redirect {
                let target = redirect_target_expr(s, &r.to);
                let _ = writeln!(
                    w,
                    "    pub fn handle(env: &mut Env, req: &Req, actor: Option<Actor>) -> Handled {{\n        let wants_json = req.wants_json();\n        let html = !wants_json;\n{actor_guard}{read_input}\n{call_head}\n            Ok(o) => {{\n                env.conn.finish_db();\n                let resp = if wants_json {{ Resp::json(200, to_json(&o)) }} else {{ Resp::redirect_safe({}, &{target}) }};\n                Handled {{ resp, {page_ok_tail} }}\n            }}\n{err_arm}        }}\n    }}\n",
                    r.status
                );
            } else if s.json_page {
                let _ = writeln!(
                    w,
                    "    pub fn handle(env: &mut Env, req: &Req, actor: Option<Actor>) -> Handled {{\n        let html = false;\n{actor_guard}{read_input}\n{call_head}\n            Ok(o) => {{\n                env.conn.finish_db();\n                Handled {{ resp: Resp::json(200, to_json(&o)), {page_ok_tail} }}\n            }}\n{err_arm}        }}\n    }}\n"
                );
            } else {
                // A layout that is a template is given the caller, kept from before the call takes it.
                let keep = if layout_template(app, s).is_some() { "        let shown = actor.clone();\n" } else { "" };
                let render = render_call(app, s, "&o", "shown.as_ref()");
                let _ = writeln!(
                    w,
                    "    pub fn handle(env: &mut Env, req: &Req, actor: Option<Actor>) -> Handled {{\n        let wants_json = req.wants_json();\n        let html = !wants_json;\n{actor_guard}{read_input}\n{keep}{call_head}\n            Ok(o) => {{\n                env.conn.finish_db();\n                let resp = if wants_json {{ Resp::json(200, to_json(&o)) }} else {{ Resp::html(200, {render}) }};\n                Handled {{ resp, {page_ok_tail} }}\n            }}\n{err_arm}        }}\n    }}\n"
                );
            }
            if s.live {
                let _ = writeln!(
                    w,
                    "    /// The live-update topics this request watches.\n    pub fn topics(req: &Req, actor: Option<&Actor>) -> Vec<String> {{\n        let mut t = Vec::new();\n        let _ = (req, actor);"
                );
                for wt in &s.watch {
                    match &wt.key {
                        None => {
                            let _ = writeln!(w, "        t.push({}.to_string());", lit(&wt.table));
                        }
                        Some((col, WatchKey::ActorId)) => {
                            let _ =
                                writeln!(w, "        if let Some(a) = actor {{\n            t.push(format!(\"{}.{col}={{}}\", a.id));\n        }}", wt.table);
                        }
                        Some((col, WatchKey::ActorSub)) => {
                            let _ = writeln!(
                                w,
                                "        if let Some(a) = actor && !a.sub.is_empty() {{\n            t.push(format!(\"{}.{col}={{}}\", a.sub));\n        }}",
                                wt.table
                            );
                        }
                        Some((col, WatchKey::Input(field))) => {
                            let m = match s.input.iter().find(|f| &f.name == field).map(|f| f.ty) {
                                Some(Ty::Text) => "text",
                                Some(Ty::Uuid) => "uuid",
                                _ => "int",
                            };
                            let _ = writeln!(
                                w,
                                "        if let Some(v) = Fields::from_req(req).ok().and_then(|f| f.{m}({}).ok().flatten()) {{\n            t.push(format!(\"{}.{col}={{v}}\"));\n        }}",
                                lit(field),
                                wt.table
                            );
                        }
                    }
                }
                let _ = writeln!(w, "        t\n    }}\n");
            }
        }
    }

    let _ = writeln!(w, "    }}\n    pub use sealed::*;\n");

    // The body, in a module of its own with no prelude. Its imports are everything it can name.
    let mut names = vec!["Cx".to_string(), "Error".to_string(), "Input".to_string(), "Output".to_string()];
    for q in &s.queries {
        if matches!(q.returns, Returns::One | Returns::OneOpt | Returns::Many) {
            let row = q.rust_row();
            if !names.contains(&row) {
                names.push(row);
            }
        }
    }
    names.extend(s.types.iter().map(|t| t.name.clone()));
    let body = s.dir.join("body.rs");
    let _ = writeln!(w, "    /// body.rs. This module has no prelude: the imports below are all the names it can use.");
    let _ = writeln!(w, "    #[no_implicit_prelude]\n    mod body {{");
    let _ = writeln!(w, "        use super::sealed::{{{}}};", names.join(", "));
    let _ = writeln!(w, "        body_scope!();\n        ::core::include!({});\n    }}\n", lit(&body.to_string_lossy()));

    let tests = if include_tests {
        tests_module(app, s, w, dynamic_bounds, d)
    } else {
        // Still run `plan::of` so every example diagnostic fires during `kumi check` and `build`.
        let _ = plan::of(app, s, d);
        Vec::new()
    };
    let _ = writeln!(w, "}}");
    (o, tests)
}

/// The rows of `WATCH`: every table a live page of the app watches, with the columns pages key on.
/// Whether a script of the app ends a user's sessions (`ends_a_users_sessions`). A server of
/// such an app checks every session cookie against the table of ended sessions.
pub(crate) fn ends_sessions(app: &App) -> bool {
    app.specs.iter().any(ends_a_users_sessions)
}

fn watch_rows(app: &App) -> String {
    let mut o = String::new();
    for (t, cols) in watched(app) {
        let _ = writeln!(o, "    ({}, &[{}]),", lit(&t), cols.iter().map(|c| lit(c)).collect::<Vec<_>>().join(", "));
    }
    o
}

/// Every table a live page of the app watches, with the columns pages key on, in the order
/// of their names.
pub(crate) fn watched(app: &App) -> Vec<(String, Vec<String>)> {
    let mut watch: std::collections::BTreeMap<&str, std::collections::BTreeSet<&str>> = Default::default();
    for s in &app.specs {
        for wt in &s.watch {
            let e = watch.entry(wt.table.as_str()).or_default();
            if let Some((col, _)) = &wt.key {
                e.insert(col.as_str());
            }
        }
        if !app.external_migrations && s.cache.as_ref().is_some_and(|c| c.watch) {
            for table in &s.reads {
                watch.entry(table.as_str()).or_default();
            }
        }
    }
    watch.into_iter().map(|(t, cols)| (t.to_string(), cols.into_iter().map(str::to_string).collect())).collect()
}

/// The script's tests, written out from its plan (`plan::of`): what is tested is decided
/// there, and the interpreter carries out the same plan. Here it only becomes Rust.
fn tests_module(app: &App, s: &Spec, w: &mut String, dynamic_bounds: bool, d: &mut Diags) -> Vec<String> {
    let plan = plan::of(app, s, d);
    let mut fns = Vec::with_capacity(plan.examples.len() + 1);
    let _ = writeln!(w, "    #[cfg(test)]\n    pub mod tests {{\n        use super::*;\n        use ::kumi_rt::prelude::*;\n        use ::kumi_rt::test::*;\n");
    test_consts(app, s, &plan, w, "        ");
    for ex in &plan.examples {
        fns.push(ex.test.clone());
        // On one line: a line break in the name would end the comment, and the rest of the
        // name would be compiled as code.
        let _ = writeln!(w, "        /// Example: {}", ex.name.replace(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'), " "));
        let _ = writeln!(w, "        pub fn {}() {{", ex.test);
        let _ = writeln!(w, "            let at = {};", lit(&ex.at));
        ex.rust_setup(w);
        ex.rust_call(w);
        ex.rust_pushes(w);
        let who = ex.caller.who();
        match &ex.expect {
            Expect::Err(err) => {
                let _ = writeln!(
                    w,
                    "            match &out.result {{\n                Err(e) => {{\n                    ex_same(at, \"the error\", e.code(), {});",
                    lit(err)
                );
                if let Some(needle) = &ex.err_detail {
                    let _ = writeln!(
                        w,
                        "                    let actual_detail = e.detail().unwrap_or(\"\");\n                    if !actual_detail.contains({0}) {{ ex_fail(at, format!(\"the error detail does not contain {{:?}}: {{actual_detail:?}}\", {0})); }}",
                        lit(needle)
                    );
                }
                if !ex.json_contains.is_empty() || !ex.json_lacks.is_empty() {
                    let any_json_err = s.errors.iter().any(|(n, _)| matches!(s.error_payloads.get(n), Some(crate::spec::ErrorPayload::Json)));
                    let env_on = app.error_envelope_message;
                    if env_on {
                        let _ = writeln!(w, "                    ::kumi_rt::http::set_error_envelope_message(true);");
                    }
                    if any_json_err {
                        let _ = writeln!(
                            w,
                            "                    let rendered_json = if e.is_raw_json() {{ ::kumi_rt::http::Resp::fail_json(e.status(), e.code(), e.detail().unwrap_or(\"\"), false, None, None).text() }} else {{ ::kumi_rt::http::Resp::fail_page(e.status(), e.code(), &e.message(), e.detail(), false, None, None).text() }};"
                        );
                    } else {
                        let _ = writeln!(
                            w,
                            "                    let rendered_json = ::kumi_rt::http::Resp::fail_page(e.status(), e.code(), &e.message(), e.detail(), false, None, None).text();"
                        );
                    }
                    for needle in &ex.json_contains {
                        let _ = writeln!(
                            w,
                            "                    if !rendered_json.contains({0}) {{ ex_fail(at, format!(\"the JSON error does not contain {{:?}}: {{rendered_json}}\", {0})); }}",
                            lit(needle)
                        );
                    }
                    for needle in &ex.json_lacks {
                        let _ = writeln!(
                            w,
                            "                    if rendered_json.contains({0}) {{ ex_fail(at, format!(\"the JSON error contains {{:?}} (expected it to be absent): {{rendered_json}}\", {0})); }}",
                            lit(needle)
                        );
                    }
                }
                let _ = writeln!(
                    w,
                    "                }}\n                Ok(o) => ex_fail(at, format!(\"the example expects error `{{}}`, but the script succeeded with {{o:?}} (called as {{}})\", {}, {})),\n            }}",
                    lit(err),
                    lit(&who)
                );
            }
            Expect::Ok { checks, absent, page, html_contains, html_lacks } => {
                let _ = writeln!(
                    w,
                    "            let o = match &out.result {{\n                Ok(o) => o,\n                Err(e) => ex_fail(at, format!(\"the example expects success, but the script returned error `{{}}`: {{e:?}} (called as {{}})\", e.code(), {})),\n            }};\n            let _ = o;",
                    lit(&who)
                );
                if s.file_out.is_some() {
                    file_checks(&ex.file, w);
                }
                if !checks.is_empty() || !absent.is_empty() || !ex.json_contains.is_empty() || !ex.json_lacks.is_empty() {
                    let _ = writeln!(w, "            let mut fails: Vec<String> = Vec::new();");
                }
                for c in checks {
                    let line = match c {
                        OutCheck::Int { field: k, optional: false, want: n } => {
                            format!("if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}, {n}) {{ fails.push(m); }}")
                        }
                        OutCheck::Int { field: k, optional: true, want: n } => {
                            format!("if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}, Some({n})) {{ fails.push(m); }}")
                        }
                        OutCheck::Float { field: k, optional: false, want: f } => format!(
                            "if !::kumi_rt::test::float_eq(o.{k}, {f:?}_f64) {{ fails.push(format!(\"output `{k}`: expected {f:?}, got {{:?}}\", o.{k})); }}"
                        ),
                        OutCheck::Float { field: k, optional: true, want: f } => format!(
                            "if !o.{k}.is_some_and(|v| ::kumi_rt::test::float_eq(v, {f:?}_f64)) {{ fails.push(format!(\"output `{k}`: expected Some({f:?}), got {{:?}}\", o.{k})); }}"
                        ),
                        OutCheck::Text { field: k, optional: false, want: x } => {
                            format!("if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}.as_str(), {}) {{ fails.push(m); }}", lit(x))
                        }
                        OutCheck::Text { field: k, optional: true, want: x } => {
                            format!("if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}.as_deref(), Some({})) {{ fails.push(m); }}", lit(x))
                        }
                        OutCheck::JsonText { field: k, optional: false, want: x } => format!(
                            "if !::kumi_rt::test::json_eq(&o.{k}, {0}) {{ fails.push(format!(\"output `{k}`: expected {{}}, got {{}}\", {0}, o.{k})); }}",
                            lit(x)
                        ),
                        OutCheck::JsonText { field: k, optional: true, want: x } => format!(
                            "if !o.{k}.as_deref().is_some_and(|v| ::kumi_rt::test::json_eq(v, {0})) {{ fails.push(format!(\"output `{k}`: expected Some({{}}), got {{:?}}\", {0}, o.{k})); }}",
                            lit(x)
                        ),
                        OutCheck::Bool { field: k, optional: false, want: b } => {
                            format!("if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}, {b}) {{ fails.push(m); }}")
                        }
                        OutCheck::Bool { field: k, optional: true, want: b } => {
                            format!("if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}, Some({b})) {{ fails.push(m); }}")
                        }
                        OutCheck::Time { field: k, optional: false, want: x } => {
                            format!("if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}.to_string().as_str(), {}) {{ fails.push(m); }}", lit(x))
                        }
                        OutCheck::Time { field: k, optional: true, want: x } => {
                            format!(
                                "if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}.map(|v| v.to_string()), Some({}.to_string())) {{ fails.push(m); }}",
                                lit(x)
                            )
                        }
                        OutCheck::RowCount { field: k, want: n } => {
                            format!("if let Some(m) = ex_same_err(\"number of rows in `{k}`\", o.{k}.len() as i64, {n}) {{ fails.push(m); }}")
                        }
                        OutCheck::ListLen { field: k, want: n } => {
                            format!("if let Some(m) = ex_same_err(\"number of items in `{k}`\", o.{k}.len() as i64, {n}) {{ fails.push(m); }}")
                        }
                        OutCheck::ListInts { field: k, want: items } => format!(
                            "if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}.clone(), vec![{}]) {{ fails.push(m); }}",
                            items.iter().map(|x| format!("{x}i64")).collect::<Vec<_>>().join(", ")
                        ),
                        OutCheck::ListTexts { field: k, want: items } => format!(
                            "if let Some(m) = ex_same_err(\"output `{k}`\", o.{k}.clone(), vec![{}]) {{ fails.push(m); }}",
                            items.iter().map(|x| format!("{}.to_string()", lit(x))).collect::<Vec<_>>().join(", ")
                        ),
                        OutCheck::Present { field: k, want: b } => {
                            format!("if let Some(m) = ex_same_err(\"whether `{k}` is present\", o.{k}.is_some(), {b}) {{ fails.push(m); }}")
                        }
                        OutCheck::Json { field: k, shape, want } => {
                            let is_obj = s.output.iter().any(|f| f.name == *k && matches!(f.ty, OutTy::Obj(..) | OutTy::Objs(_)));
                            let jm = if s.omit_none && is_obj { "json_omit_none" } else { "json" };
                            let write = match shape {
                                plan::JsonOf::One => format!("o.{k}.{jm}(&mut s);"),
                                plan::JsonOf::Opt => format!("match &o.{k} {{ Some(v) => v.{jm}(&mut s), None => s.push_str(\"null\") }}"),
                                plan::JsonOf::List => format!(
                                    "s.push('['); for (i, v) in o.{k}.iter().enumerate() {{ if i > 0 {{ s.push(','); }} v.{jm}(&mut s); }} s.push(']');"
                                ),
                            };
                            format!(
                                "{{ let mut s = String::new(); {write} if let Some(m) = ex_json_err(\"output `{k}`\", &s, {}) {{ fails.push(m); }} }}",
                                lit(want)
                            )
                        }
                    };
                    let _ = writeln!(w, "            {line}");
                }
                for k in absent {
                    let _ = writeln!(w, "            if let Some(m) = ex_same_err(\"whether `{k}` is present\", o.{k}.is_some(), false) {{ fails.push(m); }}");
                }
                if !ex.json_contains.is_empty() || !ex.json_lacks.is_empty() {
                    let _ = writeln!(w, "            let rendered_json = to_json(o);");
                    for needle in &ex.json_contains {
                        let _ = writeln!(
                            w,
                            "            if !rendered_json.contains({0}) {{ fails.push(format!(\"the JSON output does not contain {{:?}}: {{rendered_json}}\", {0})); }}",
                            lit(needle)
                        );
                    }
                    for needle in &ex.json_lacks {
                        let _ = writeln!(
                            w,
                            "            if rendered_json.contains({0}) {{ fails.push(format!(\"the JSON output contains {{:?}} (expected it to be absent): {{rendered_json}}\", {0})); }}",
                            lit(needle)
                        );
                    }
                }
                if !checks.is_empty() || !absent.is_empty() || !ex.json_contains.is_empty() || !ex.json_lacks.is_empty() {
                    let _ = writeln!(w, "            if !fails.is_empty() {{ ex_fail(at, fails.join(\"\\n\")); }}");
                }
                if let Some(want_status) = ex.status {
                    let _ = writeln!(
                        w,
                        "            let got_status = out.effects.status.unwrap_or({});\n            if got_status != {want_status} {{ ex_fail(at, format!(\"expected HTTP status {want_status}, got {{got_status}}\")); }}",
                        s.success_status
                    );
                }
                if let Some(how) = page {
                    // A layout that shows the caller is rendered for the example's caller.
                    let render = match how {
                        plan::Render::Plain => "render(o)",
                        plan::Render::ForCaller => "render_with(o, shown.as_ref(), ::kumi_rt::http::FormState::none())",
                        plan::Render::WithForm => "render_with(o, None, ::kumi_rt::http::FormState::none())",
                    };
                    let _ = writeln!(
                        w,
                        "            let shown: Option<Actor> = {};\n            let html = {render};\n            let _ = (&html, &shown);",
                        ex.caller.rust()
                    );
                    if !(html_contains.is_empty() && html_lacks.is_empty()) {
                        let _ = writeln!(
                            w,
                            "            if let Some(why) = ::kumi_rt::test::html_misses(\"the page\", &html, &[{}], &[{}]) {{ ex_fail(at, why); }}",
                            lits(html_contains),
                            lits(html_lacks)
                        );
                    }
                    if let Some(want_hit) = ex.cache_hit {
                        let bucket_secs = s.cache.as_ref().map_or(0, |c| c.bucket_secs);
                        let tz_expr = s.cache.as_ref().and_then(|c| c.tz.as_deref()).map_or("None".to_string(), |z| format!("Some({})", lit(z)));
                        let authed = s.cache.as_ref().is_some_and(|c| c.mode != CacheMode::Public);
                        let fields2: Vec<String> = ex.input.iter().map(|a| format!("{}: {}", a.name, a.rust())).collect();
                        let render2 = match how {
                            plan::Render::Plain => "render(o2)",
                            plan::Render::ForCaller => "render_with(o2, shown.as_ref(), ::kumi_rt::http::FormState::none())",
                            plan::Render::WithForm => "render_with(o2, None, ::kumi_rt::http::FormState::none())",
                        };
                        let _ = writeln!(w, "            {{");
                        if ex.has_env && !ex.env_vars.is_empty() {
                            let pairs: Vec<String> = ex.env_vars.iter().map(|(k, v)| format!("({}, {})", lit(k), lit(v))).collect();
                            let _ = writeln!(w, "                ::kumi_rt::run::set_test_env(&[{}]);", pairs.join(", "));
                        }
                        let _ = writeln!(w, "                let input2 = Input {{ {} }};", fields2.join(", "));
                        let _ = writeln!(w, "                let out2 = call(&mut t.env(), shown.clone(), input2);");
                        if ex.has_env {
                            let _ = writeln!(w, "                ::kumi_rt::run::clear_test_env();");
                        }
                        let _ = writeln!(
                            w,
                            "                let html2 = match &out2.result {{\n                    Ok(o2) => {render2},\n                    Err(e) => ex_fail(at, format!(\"cache_hit second call failed with `{{}}`: {{e:?}}\", e.code())),\n                }};\n                match ::kumi_rt::cache::verify_roundtrip({bucket_secs}, {tz_expr}, t.now_ms, html.as_bytes(), html2.as_bytes(), \"text/html; charset=utf-8\", shown.is_some(), {authed}) {{\n                    Ok(hit) => ex_same(at, \"response cache hit (cache_hit)\", hit, {want_hit}),\n                    Err(why) => ex_fail(at, format!(\"cache_hit verification failed: {{why}}\")),\n                }}\n            }}"
                        );
                    }
                } else if let Some(want_hit) = ex.cache_hit
                    && s.file_out.is_some()
                {
                    let bucket_secs = s.cache.as_ref().map_or(0, |c| c.bucket_secs);
                    let tz_expr = s.cache.as_ref().and_then(|c| c.tz.as_deref()).map_or("None".to_string(), |z| format!("Some({})", lit(z)));
                    let authed = s.cache.as_ref().is_some_and(|c| c.mode != CacheMode::Public);
                    let fields2: Vec<String> = ex.input.iter().map(|a| format!("{}: {}", a.name, a.rust())).collect();
                    let _ = writeln!(w, "            {{");
                    let _ = writeln!(w, "                let shown: Option<Actor> = {};", ex.caller.rust());
                    if ex.has_env && !ex.env_vars.is_empty() {
                        let pairs: Vec<String> = ex.env_vars.iter().map(|(k, v)| format!("({}, {})", lit(k), lit(v))).collect();
                        let _ = writeln!(w, "                ::kumi_rt::run::set_test_env(&[{}]);", pairs.join(", "));
                    }
                    let _ = writeln!(w, "                let input2 = Input {{ {} }};", fields2.join(", "));
                    let _ = writeln!(w, "                let out2 = call(&mut t.env(), shown.clone(), input2);");
                    if ex.has_env {
                        let _ = writeln!(w, "                ::kumi_rt::run::clear_test_env();");
                    }
                    let _ = writeln!(
                        w,
                        "                let b1 = o.file.made().unwrap_or_else(|| ex_fail(at, \"cache_hit requires an in-memory file answer, not FileAnswer::kept\".to_string()));\n                let o2 = match &out2.result {{\n                    Ok(o2) => o2,\n                    Err(e) => ex_fail(at, format!(\"cache_hit second call failed with `{{}}`: {{e:?}}\", e.code())),\n                }};\n                let b2 = o2.file.made().unwrap_or_else(|| ex_fail(at, \"cache_hit second call returned FileAnswer::kept\".to_string()));\n                let ctype = ANSWERS.types.iter().find(|t| o.file.content_type() == Some(**t)).copied().unwrap_or(\"application/octet-stream\");\n                match ::kumi_rt::cache::verify_roundtrip({bucket_secs}, {tz_expr}, t.now_ms, b1, b2, ctype, shown.is_some(), {authed}) {{\n                    Ok(hit) => ex_same(at, \"response cache hit (cache_hit)\", hit, {want_hit}),\n                    Err(why) => ex_fail(at, format!(\"cache_hit verification failed: {{why}}\")),\n                }}\n            }}"
                    );
                } else if let Some(want_hit) = ex.cache_hit
                    && s.json_page
                {
                    let bucket_secs = s.cache.as_ref().map_or(0, |c| c.bucket_secs);
                    let tz_expr = s.cache.as_ref().and_then(|c| c.tz.as_deref()).map_or("None".to_string(), |z| format!("Some({})", lit(z)));
                    let authed = s.cache.as_ref().is_some_and(|c| c.mode != CacheMode::Public);
                    let fields2: Vec<String> = ex.input.iter().map(|a| format!("{}: {}", a.name, a.rust())).collect();
                    let _ = writeln!(w, "            {{");
                    let _ = writeln!(w, "                let shown: Option<Actor> = {};", ex.caller.rust());
                    if ex.has_env && !ex.env_vars.is_empty() {
                        let pairs: Vec<String> = ex.env_vars.iter().map(|(k, v)| format!("({}, {})", lit(k), lit(v))).collect();
                        let _ = writeln!(w, "                ::kumi_rt::run::set_test_env(&[{}]);", pairs.join(", "));
                    }
                    let _ = writeln!(w, "                let input2 = Input {{ {} }};", fields2.join(", "));
                    let _ = writeln!(w, "                let out2 = call(&mut t.env(), shown.clone(), input2);");
                    if ex.has_env {
                        let _ = writeln!(w, "                ::kumi_rt::run::clear_test_env();");
                    }
                    let _ = writeln!(
                        w,
                        "                let j1 = to_json(o);\n                let j2 = match &out2.result {{\n                    Ok(o2) => to_json(o2),\n                    Err(e) => ex_fail(at, format!(\"cache_hit second call failed with `{{}}`: {{e:?}}\", e.code())),\n                }};\n                match ::kumi_rt::cache::verify_roundtrip({bucket_secs}, {tz_expr}, t.now_ms, j1.as_bytes(), j2.as_bytes(), \"application/json; charset=utf-8\", shown.is_some(), {authed}) {{\n                    Ok(hit) => ex_same(at, \"response cache hit (cache_hit)\", hit, {want_hit}),\n                    Err(why) => ex_fail(at, format!(\"cache_hit verification failed: {{why}}\")),\n                }}\n            }}"
                    );
                }
            }
        }
        // A failed example of an action with a `form`: the form's page as a browser gets it again.
        if let Some(form) = &ex.form {
            let typed: Vec<String> = form.typed.iter().map(|(k, v)| format!("({}.to_string(), {}.to_string())", lit(k), lit(v))).collect();
            let fields: Vec<String> = form.input.iter().map(|a| format!("{}: {}", a.name, a.rust())).collect();
            let (typed, fields, name, id, actor) = (typed.join(", "), fields.join(", "), &form.page, &form.page_id, ex.caller.rust());
            let _ = writeln!(
                w,
                "            if let Err(e) = &out.result {{\n                let form = ::kumi_rt::http::FormState::failed(vec![{typed}], e.detail(), &e.message()).with_context({act}, {anc});\n                let shown: Option<Actor> = {actor};\n                let page = crate::{name}::call(&mut t.env(), shown.clone(), crate::{name}::Input {{ {fields} }});\n                let html = match &page.result {{\n                    Ok(o) => crate::{name}::render_with(o, shown.as_ref(), &form),\n                    Err(e) => ex_fail(at, format!(\"the form's page `{id}` did not render again: it returned error `{{}}`: {{e:?}}\", e.code())),\n                }};",
                act = lit(&s.id),
                anc = lit(s.form_anchor.as_deref().unwrap_or(""))
            );
            let _ = writeln!(
                w,
                "                if let Some(why) = ::kumi_rt::test::html_misses(\"the form's page, shown again,\", &html, &[{}], &[{}]) {{ ex_fail(at, why); }}",
                lits(&form.html_contains),
                lits(&form.html_lacks)
            );
            let _ = writeln!(w, "            }}");
        }
        if let Some(n) = ex.mails {
            let _ = writeln!(w, "            ex_same(at, \"number of mails queued\", out.effects.mails.len() as i64, {n});");
        }
        for needle in &ex.mail_contains {
            let _ = writeln!(
                w,
                "            if !out.effects.mails.iter().any(|m| m.contains({0})) {{\n                ex_fail(at, format!(\"no queued mail contains {{:?}}; queued: {{:?}}\", {0}, out.effects.mails));\n            }}",
                lit(needle)
            );
        }
        for needle in &ex.mail_lacks {
            let _ = writeln!(
                w,
                "            if let Some(m) = out.effects.mails.iter().find(|m| m.contains({0})) {{\n                ex_fail(at, format!(\"a queued mail contains {{:?}}, which the example's mail_lacks says none may; mail: {{m:?}}\", {0}));\n            }}",
                lit(needle)
            );
        }
        for mc in &ex.mail {
            let to_expr = mc.to.as_deref().map_or("None".to_string(), |v| format!("Some({})", lit(v)));
            let subj_expr = mc.subject.as_deref().map_or("None".to_string(), |v| format!("Some({})", lit(v)));
            let contains_expr: Vec<String> = mc.contains.iter().map(|n| lit(n)).collect();
            let lacks_expr: Vec<String> = mc.lacks.iter().map(|n| lit(n)).collect();
            let _ = writeln!(
                w,
                "            {{\n                let want_to: Option<&str> = {to_expr};\n                let want_subject: Option<&str> = {subj_expr};\n                let want_contains: &[&str] = &[{}];\n                let want_lacks: &[&str] = &[{}];\n                let matched = out.effects.mails.iter().any(|m| {{\n                    want_to.is_none_or(|t| m.to == t)\n                        && want_subject.is_none_or(|s| m.subject.contains(s))\n                        && want_contains.iter().all(|n| m.contains(n))\n                        && want_lacks.iter().all(|n| !m.contains(n))\n                }});\n                if !matched {{\n                    let scoped: Vec<&_> = match want_to {{\n                        Some(t) => out.effects.mails.iter().filter(|m| m.to == t).collect(),\n                        None => out.effects.mails.iter().collect(),\n                    }};\n                    let shown_mails = if scoped.is_empty() {{ format!(\"all queued: {{:?}}\", out.effects.mails) }} else {{ format!(\"queued to {{:?}}: {{scoped:?}}\", want_to.unwrap_or(\"\")) }};\n                    ex_fail(at, format!(\"no queued mail matched mail check (to={{want_to:?}}, subject={{want_subject:?}}, contains={{want_contains:?}}, lacks={{want_lacks:?}}); {{shown_mails}}\"));\n                }}\n            }}",
                contains_expr.join(", "),
                lacks_expr.join(", "),
            );
        }
        if !ex.headers_contain.is_empty() {
            let normal: String = ex
                .effective_headers
                .iter()
                .filter(|(k, _)| !k.eq_ignore_ascii_case("www-authenticate"))
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join("\n");
            let www_auth: String = ex
                .effective_headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("www-authenticate"))
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join("\n");
            let _ = writeln!(w, "            let mut hdrs = String::from({});", lit(&normal));
            if s.file_out.is_some() {
                let _ = writeln!(
                    w,
                    "            if let Ok(o) = &out.result {{\n                for (k, v) in o.file.headers() {{\n                    if !hdrs.is_empty() {{ hdrs.push('\\n'); }}\n                    hdrs.push_str(&format!(\"{{k}}: {{v}}\"));\n                }}\n            }}"
                );
            }
            if !www_auth.is_empty() {
                let _ = writeln!(
                    w,
                    "            if matches!(&out.result, Err(Error::Unauthorized)) {{\n                if !hdrs.is_empty() {{ hdrs.push('\\n'); }}\n                hdrs.push_str({});\n            }}",
                    lit(&www_auth)
                );
            }
            if has_redirect_err(s) {
                let _ = writeln!(
                    w,
                    "            if let Err(Error::Redirect(to)) = &out.result {{\n                for (k, v) in ::kumi_rt::http::Resp::redirect_safe(303, to).headers {{\n                    if !hdrs.is_empty() {{ hdrs.push('\\n'); }}\n                    hdrs.push_str(&k);\n                    hdrs.push_str(\": \");\n                    hdrs.push_str(&v);\n                }}\n            }}"
                );
            }
            let _ = writeln!(
                w,
                "            if let Err(e) = &out.result {{\n                if let Some(secs) = out.effects.retry_after.or_else(|| e.retry_after()) {{\n                    if !hdrs.is_empty() {{ hdrs.push('\\n'); }}\n                    hdrs.push_str(&format!(\"retry-after: {{secs}}\"));\n                }}\n            }}"
            );
            let _ = writeln!(w, "            let hdrs = hdrs;");
            for needle in &ex.headers_contain {
                let _ = writeln!(
                    w,
                    "            if !hdrs.contains({0}) {{\n                ex_fail(at, format!(\"response headers do not contain {{:?}}; headers:\\n{{hdrs}}\", {0}));\n            }}",
                    lit(needle)
                );
            }
        }
        match ex.session {
            Some(SessionWant::SignedIn) => {
                let _ =
                    writeln!(w, "            ex_same(at, \"the session change\", matches!(out.effects.session, Some(SessionChange::SignIn {{ .. }})), true);");
            }
            Some(SessionWant::SignedOut) => {
                let _ = writeln!(w, "            ex_same(at, \"the session change\", matches!(out.effects.session, Some(SessionChange::SignOut)), true);");
            }
            Some(SessionWant::Unchanged) => {
                let _ = writeln!(w, "            ex_same(at, \"the session change\", out.effects.session.is_none(), true);");
            }
            None => {}
        }
        for (name, want_val) in &ex.cookies_set {
            let _ = writeln!(
                w,
                "            {{ let got = out.effects.cookies.iter().find_map(|c| match c {{ ::kumi_rt::run::CookieChange::Set {{ name, value, .. }} if name == {0} => Some(value.as_str()), _ => None }}); ex_same(at, {1}, got, Some({2})); }}",
                lit(name),
                lit(&format!("cookie `{name}` set")),
                lit(want_val)
            );
        }
        for name in &ex.cookies_cleared {
            let _ = writeln!(
                w,
                "            ex_same(at, {1}, out.effects.cookies.iter().any(|c| matches!(c, ::kumi_rt::run::CookieChange::Clear {{ name }} if name == {0})), true);",
                lit(name),
                lit(&format!("cookie `{name}` cleared"))
            );
        }
        if let Some(n) = ex.jobs {
            let _ = writeln!(w, "            ex_same(at, \"number of jobs queued\", out.effects.jobs.len() as i64, {n});");
        }
        if let Some(want_next) = &ex.next_step {
            let expected = match want_next {
                Some(st) => format!("Some({})", lit(st)),
                None => "None".to_string(),
            };
            let _ = writeln!(w, "            ex_same(at, \"next step\", out.effects.next_step.as_ref().map(|(s, _)| s.as_str()), {expected});");
        }
        for jc in &ex.jobs_queued {
            let script_expr = jc.script.as_deref().map_or("None".to_string(), |v| format!("Some({})", lit(v)));
            let key_expr = jc.key.as_deref().map_or("None".to_string(), |v| format!("Some({})", lit(v)));
            let input_expr = jc.input.as_deref().map_or("None".to_string(), |v| format!("Some({})", lit(v)));
            let contains_expr: Vec<String> = jc.contains.iter().map(|n| lit(n)).collect();
            let lacks_expr: Vec<String> = jc.lacks.iter().map(|n| lit(n)).collect();
            let _ = writeln!(
                w,
                "            {{\n                let want_script: Option<&str> = {script_expr};\n                let want_key: Option<&str> = {key_expr};\n                let want_input: Option<&str> = {input_expr};\n                let want_contains: &[&str] = &[{}];\n                let want_lacks: &[&str] = &[{}];\n                let matched = out.effects.jobs.iter().any(|j| {{\n                    want_script.is_none_or(|s| j.script == s)\n                        && want_key.is_none_or(|k| j.key.as_deref() == Some(k))\n                        && want_input.is_none_or(|exp| ::kumi_rt::json::matches_subset(&j.payload, exp))\n                        && want_contains.iter().all(|n| j.payload.contains(n))\n                        && want_lacks.iter().all(|n| !j.payload.contains(n))\n                }});\n                if !matched {{\n                    ex_fail(at, format!(\"no queued job matched jobs_queued check (script={{want_script:?}}, key={{want_key:?}}, input={{want_input:?}}, contains={{want_contains:?}}, lacks={{want_lacks:?}}); queued: {{:?}}\", out.effects.jobs));\n                }}\n            }}",
                contains_expr.join(", "),
                lacks_expr.join(", "),
            );
        }
        if let Some(n) = ex.http_sent {
            let _ = writeln!(w, "            ex_same(at, \"number of requests to other servers, made or stored\", out.effects.http.len() as i64, {n});");
        }
        for needle in &ex.http_contains {
            let _ = writeln!(
                w,
                "            if !out.effects.http.iter().any(|r| r.shown().contains({0})) {{\n                ex_fail(at, format!(\"no request to another server contains {{:?}}; requests: {{:?}}\", {0}, out.effects.http.iter().map(|r| r.shown()).collect::<Vec<_>>()));\n            }}",
                lit(needle)
            );
        }
        for needle in &ex.http_lacks {
            let _ = writeln!(
                w,
                "            if let Some(r) = out.effects.http.iter().map(|r| r.shown()).find(|r| r.contains({0})) {{\n                ex_fail(at, format!(\"a request to another server contains {{:?}}, which the example's http_lacks says none may; the request: {{r:?}}\", {0}));\n            }}",
                lit(needle)
            );
        }
        for (sql, want) in &ex.db {
            let what = lit(&format!("db check `{sql}`"));
            match want {
                DbWant::Int(n) => {
                    let _ = writeln!(w, "            ex_same(at, {what}, t.int({}), {n});", lit(sql));
                }
                DbWant::Float(f) => {
                    let _ = writeln!(
                        w,
                        "            {{ let got = t.float({}); if !::kumi_rt::test::float_eq(got, {f:?}_f64) {{ ex_fail(at, format!(\"{{}}: expected {f:?}, got {{got:?}}\", {what})); }} }}",
                        lit(sql)
                    );
                }
                DbWant::Text(x) => {
                    let _ = writeln!(w, "            ex_same(at, {what}, t.text({}).as_str(), {});", lit(sql), lit(x));
                }
                DbWant::Flag(b) => {
                    let _ = writeln!(w, "            ex_same(at, {what}, t.int({}) != 0, {b});", lit(sql));
                }
                DbWant::Opens(expected) => {
                    let _ = writeln!(
                        w,
                        "            {{ let raw = t.text({}); let opened = ::kumi_rt::crypto::Crypto::for_call(0, true).try_open(&raw); match opened {{ Ok(plain) => ex_same(at, {what}, plain.as_str(), {}), Err(why) => ex_fail(at, format!(\"{{}}: expected sealed value opening to {{:?}}, but open failed ({{why}}; raw={{raw:?}})\", {what}, {})) }} }}",
                        lit(sql),
                        lit(expected),
                        lit(expected),
                    );
                }
            }
        }
        for (sql, n) in &ex.db_rows {
            let _ = writeln!(w, "            ex_same(at, {}, t.int({}), {n});", lit(&format!("the number of rows of db check `{sql}`")), lit(&rows_of(sql)));
        }
        let _ = writeln!(w, "            t.check(INVARIANTS, at);\n        }}\n");
    }

    // Property test: sequences of calls, each on a database that holds the seed's rows and
    // nothing else. The inputs depend on the script and the sequence only.
    let _ = writeln!(
        w,
        "        /// Generated inputs in short sequences, each starting from the seed file's rows: the\n        /// script never panics, never hits a database error, and every invariant still holds."
    );
    fns.push(plan::PROPERTY_TEST.to_string());
    let _ = writeln!(w, "        pub fn {}() {{", plan::PROPERTY_TEST);
    plan.property.rust_head_for(&s.id, dynamic_bounds, w);
    let _ = writeln!(
        w,
        "                    trace.call(format!(\"{{input:?}} as {{actor:?}}\"));\n                    let out = match ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| call(&mut t.env(), actor, input))) {{\n                        Ok(out) => out,\n                        Err(p) => {{\n                            let msg = p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<::std::string::String>().map(|s| s.as_str())).unwrap_or(\"panic\");\n                            panic!(\"{{}}\", trace.fail(&format!(\"the script panicked: {{msg}}\")));\n                        }}\n                    }};"
    );
    // A call PostgreSQL stopped for colliding with another one is not the script's doing.
    let innocent = if plan.property.retries { "&& !::kumi_rt::postgres::retryable(e) " } else { "" };
    let _ = writeln!(
        w,
        "                    if let Err(Error::Db(e)) = &out.result {innocent}{{\n                        panic!(\"{{}}\", trace.db_error(e));\n                    }}"
    );
    if plan.property.page {
        let _ = writeln!(
            w,
            "                    if let Ok(o) = &out.result {{\n                        if let Err(p) = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {{ let _ = render(o); }})) {{\n                            let msg = p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<::std::string::String>().map(|s| s.as_str())).unwrap_or(\"panic\");\n                            panic!(\"{{}}\", trace.fail(&format!(\"the view panicked: {{msg}}\")));\n                        }}\n                    }}"
        );
    }
    if s.file_out.is_some() {
        // Whatever the input, the file is one the spec allows: a type of its list, within its bytes.
        let _ = writeln!(
            w,
            "                    if let Ok(o) = &out.result\n                        && let Err(why) = ::kumi_rt::files::check_answer(&ANSWERS, &o.file)\n                    {{\n                        panic!(\"{{}}\", trace.fail(&format!(\"the script {{why}}\")));\n                    }}"
        );
    }
    let _ = writeln!(
        w,
        "                    if let Some(b) = t.broken(INVARIANTS) {{\n                        panic!(\"{{}}\", trace.broken(&b));\n                    }}\n                }}\n            }}\n        }}\n    }}"
    );
    fns
}

/// What an example of a script that answers a file checks about the file: always that the
/// spec allows it, then what the example says.
fn file_checks(want: &crate::spec::FileWant, w: &mut String) {
    let _ = writeln!(
        w,
        "            if let Err(why) = ::kumi_rt::files::check_answer(&ANSWERS, &o.file) {{\n                ex_fail(at, format!(\"the script {{why}}\"));\n            }}"
    );
    if let Some(id) = want.kept {
        let _ = writeln!(w, "            ex_same(at, \"the kept file answered (file_kept)\", o.file.kept_id(), Some({id}));");
    }
    if let Some(name) = &want.name {
        let _ = writeln!(w, "            ex_same(at, \"the file's name\", o.file.name(), Some({}));", lit(name));
    }
    if let Some(ty) = &want.content_type {
        let _ = writeln!(w, "            ex_same(at, \"the file's type\", o.file.content_type(), Some({}));", lit(ty));
    }
    if let Some(n) = want.bytes {
        let _ = writeln!(w, "            ex_same(at, \"the file's size in bytes\", o.file.made().map(|b| b.len() as i64), Some({n}));");
    }
    if !want.text_contains.is_empty() || !want.text_lacks.is_empty() {
        let _ = writeln!(
            w,
            "            let text = match o.file.made().map(::std::string::String::from_utf8_lossy) {{\n                Some(text) => text,\n                None => ex_fail(at, \"the example says what the file's text contains or lacks, but the script answered a kept file (FileAnswer::kept): its bytes are in the store, not in the answer\".to_string()),\n            }};"
        );
        for needle in &want.text_contains {
            let _ = writeln!(
                w,
                "            if !text.contains({0}) {{\n                ex_fail(at, format!(\"the file does not contain {{:?}}:\\n{{text}}\", {0}));\n            }}",
                lit(needle)
            );
        }
        for needle in &want.text_lacks {
            let _ = writeln!(
                w,
                "            if text.contains({0}) {{\n                ex_fail(at, format!(\"the file contains {{:?}} (expected it to be absent):\\n{{text}}\", {0}));\n            }}",
                lit(needle)
            );
        }
    }
}

fn redirect_uses_input(s: &Spec) -> bool {
    let Some(r) = &s.redirect else { return false };
    r.to.split('{').skip(1).any(|part| {
        let field = part.split('}').next().unwrap_or("");
        !s.output.iter().any(|f| f.name == field && matches!(f.ty, OutTy::Scalar(_, false)))
            && s.input.iter().any(|f| f.name == field && !f.optional && !f.list)
    })
}

fn redirect_target_expr(s: &Spec, to: &str) -> String {
    let lookup = |field: &str| -> (bool, bool) {
        if let Some(f) = s.output.iter().find(|f| f.name == field && matches!(f.ty, OutTy::Scalar(_, false))) {
            (false, matches!(f.ty, OutTy::Scalar(Ty::Text | Ty::Uuid, false)))
        } else if let Some(f) = s.input.iter().find(|f| f.name == field && !f.optional && !f.list) {
            (true, matches!(f.ty, Ty::Text | Ty::Uuid))
        } else {
            (false, false)
        }
    };
    if let Some(field) = to.strip_prefix('{').and_then(|r| r.strip_suffix('}'))
        && !field.is_empty()
        && !field.contains(['{', '}'])
    {
        let (from_in, is_text) = lookup(field);
        let obj = if from_in { "_redir_in" } else { "o" };
        return if is_text { format!("{obj}.{field}.clone()") } else { format!("{obj}.{field}.to_string()") };
    }
    let (mut fmt, mut args) = (String::new(), Vec::new());
    let mut rest = to;
    while let Some(at) = rest.find('{') {
        fmt.push_str(&rest[..at]);
        let end = rest[at..].find('}').map(|e| at + e).unwrap_or(rest.len());
        let field = &rest[at + 1..end];
        fmt.push_str("{}");
        let (from_in, is_text) = lookup(field);
        let obj = if from_in { "_redir_in" } else { "o" };
        args.push(if is_text { format!("::kumi_rt::fmt::url(&{obj}.{field})") } else { format!("{obj}.{field}") });
        rest = &rest[(end + 1).min(rest.len())..];
    }
    fmt.push_str(rest);
    if args.is_empty() { format!("{}.to_string()", lit(&fmt)) } else { format!("format!({}, {})", lit(&fmt), args.join(", ")) }
}

/// Crate-root module holding app-wide test constants (`SCHEMA`, `APP_SEED`, `INVARIANTS`,
/// etc.) once per compiled test crate instead of duplicating them inside every script's
/// `mod tests`. Only emitted when generating test or trace crates (`include_tests`).
pub fn test_consts_mod(app: &App, need_watch: bool) -> String {
    let mut o = String::new();
    // Escaping a large SQL seed once per app avoids repeating the work across shards.
    let (schema, seed) = app.test_sql_literals.get_or_init(|| (lit(&app.schema), lit(app.seed.as_deref().unwrap_or(""))));
    o.push_str("#[cfg(test)]\npub(crate) mod __kumi_test_consts {\n");
    let _ = writeln!(o, "    pub(crate) const DATABASE: &str = {};", lit(app.database.name()));
    let _ = writeln!(o, "    pub(crate) const SCHEMA: &str = {schema};");
    let _ = writeln!(o, "    pub(crate) const APP_SEED: &str = {seed};");
    let _ = writeln!(o, "    pub(crate) const SEED_FILE: &str = {};", lit(plan::seed_file(app)));
    let _ = writeln!(o, "    pub(crate) const SEED_IDS: &[i64] = &[{}];", app.seed_ids.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "));
    if need_watch {
        let _ = writeln!(
            o,
            "    /// What the app's live pages watch, for the examples that say what a call pushes.\n    pub(crate) const WATCH: &[(&str, &[&str])] = &[\n{}    ];",
            watch_rows(app).replace("    (", "        (")
        );
    }
    o.push_str("    pub(crate) const INVARIANTS: &[(&str, &str, i64)] = &[\n");
    for inv in &app.invariants {
        let _ = writeln!(o, "        ({}, {}, {}),", lit(&inv.name), lit(&inv.sql), inv.is);
    }
    o.push_str("    ];\n}\n\n");
    o
}

/// The constants a script's tests read: the database, its rows and the invariants.
/// App-wide SQL and invariants are hoisted once to crate root (`__kumi_test_consts`).
pub(crate) fn test_consts(app: &App, s: &Spec, plan: &plan::Plan, w: &mut String, pad: &str) {
    let _ = writeln!(w, "{pad}use crate::__kumi_test_consts::{{APP_SEED, DATABASE, SCHEMA, SEED_FILE, SEED_IDS}};");
    let _ = writeln!(w, "{pad}const FILE: &str = {};", lit(&s.file));
    if plan.watch.is_some() {
        let _ = writeln!(w, "{pad}use crate::__kumi_test_consts::WATCH;");
    }
    let same_invariants = s.invariants.is_empty()
        && plan.invariants.len() == app.invariants.len()
        && plan.invariants.iter().zip(&app.invariants).all(|((n, q, is), inv)| n == &inv.name && q == &inv.sql && *is == inv.is);
    if same_invariants {
        let _ = writeln!(w, "{pad}use crate::__kumi_test_consts::INVARIANTS;\n");
    } else {
        let _ = writeln!(w, "{pad}const INVARIANTS: &[(&str, &str, i64)] = &[");
        for (name, sql, is) in &plan.invariants {
            let _ = writeln!(w, "{pad}    ({}, {}, {is}),", lit(name), lit(sql));
        }
        let _ = writeln!(w, "{pad}];\n");
    }
}

/// Scan Rust source (comments and strings stripped) for helper module stems referenced via
/// `helpers::<stem>`, `helpers::{a, b}`, and (when `allow_super` is true, inside `helpers/*.rs`)
/// `super::<stem>` or `super::{a, b}`.
pub(crate) fn scan_helper_refs(src: &str, known: &[(String, String)], allow_super: bool, out: &mut Vec<String>) {
    let has = |cand: &str| known.iter().any(|(k, _)| k == cand);
    let code = crate::spec::strip_rust_comments_and_strings(src);
    let b = code.as_bytes();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while i < b.len() {
        if !is_ident(b[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && is_ident(b[i]) {
            i += 1;
        }
        let word = &code[start..i];
        if !(word == "helpers" || (allow_super && word == "super")) {
            continue;
        }
        let mut j = i;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        if b.get(j..j + 2) != Some(b"::") {
            continue;
        }
        j += 2;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        // A glob or a namespace alias can reach any sibling without
        // spelling its stem here. Keep the whole namespace in that case.
        let all = |out: &mut Vec<String>| out.extend(known.iter().map(|(stem, _)| stem.clone()));
        if b.get(j) == Some(&b'*') {
            all(out);
            return;
        }
        if b.get(j) == Some(&b'{') {
            j += 1;
            let mut depth = 1usize;
            let mut at_item_start = true;
            while j < b.len() && depth > 0 {
                match b[j] {
                    // A redundant nested group like `helpers::{{a, b}}` has no
                    // leading stem. A nested group under `a::` needs only a.
                    b'*' | b'{' if depth == 1 && at_item_start => {
                        all(out);
                        return;
                    }
                    b'{' => {
                        depth += 1;
                        j += 1;
                    }
                    b'}' => {
                        depth -= 1;
                        j += 1;
                    }
                    b',' if depth == 1 => {
                        at_item_start = true;
                        j += 1;
                    }
                    c if depth == 1 && c.is_ascii_whitespace() => {
                        j += 1;
                    }
                    c if depth == 1 && is_ident(c) => {
                        let s = j;
                        while j < b.len() && is_ident(b[j]) {
                            j += 1;
                        }
                        if at_item_start {
                            let cand = &code[s..j];
                            if cand == "self" {
                                all(out);
                                return;
                            }
                            if has(cand) {
                                out.push(cand.to_string());
                            }
                            at_item_start = false;
                        }
                    }
                    _ => {
                        if depth == 1 {
                            at_item_start = false;
                        }
                        j += 1;
                    }
                }
            }
        } else if j < b.len() && is_ident(b[j]) {
            let s = j;
            while j < b.len() && is_ident(b[j]) {
                j += 1;
            }
            let cand = &code[s..j];
            if has(cand) {
                out.push(cand.to_string());
            }
        }
    }
}

/// Transitive closure of `helpers/<stem>.rs` modules referenced by `sources` (script bodies or
/// test files) plus any `seed_stems` (such as `<stem>` for `helpers/<stem>_test.rs`).
pub fn used_helpers(app: &App, sources: &[&str], seed_stems: &[&str]) -> std::collections::BTreeSet<String> {
    let mut needed = std::collections::BTreeSet::new();
    if app.helpers.is_empty() {
        return needed;
    }
    for &s in seed_stems {
        if app.helpers.iter().any(|(k, _)| k == s) {
            needed.insert(s.to_string());
        }
    }
    let mut found = Vec::new();
    for &src in sources {
        scan_helper_refs(src, &app.helpers, false, &mut found);
    }
    needed.extend(found);
    if !needed.is_empty() {
        // Dependents precede dependencies in reverse order. Add whole cycles together
        // and walk their outgoing edges without rescanning any helper source.
        let mut crates = std::collections::BTreeSet::<&String>::new();
        for group in helper_groups(app).iter().rev() {
            if crates.contains(&group.crate_name) || group.stems.iter().any(|s| needed.contains(s)) {
                needed.extend(group.stems.iter().cloned());
                crates.extend(&group.dep_crates);
            }
        }
    }
    needed
}

pub fn used_helpers_for_specs(app: &App, specs: &[&Spec]) -> std::collections::BTreeSet<String> {
    let sources: Vec<&str> = specs.iter().map(|s| s.body.as_str()).collect();
    used_helpers(app, &sources, &[])
}

pub fn used_helpers_for_test(app: &App, stem: &str, src: &str) -> std::collections::BTreeSet<String> {
    let short = stem.strip_suffix("_test").unwrap_or(stem);
    used_helpers(app, &[src], &[short])
}

/// Name of the per-app shared types crate holding `types.toml` structs.
pub const TYPES_CRATE: &str = "kumi_app_types";

/// One strongly connected component of `helpers/*.rs` compiled as its own rlib (`kumi_h_<stem>`),
/// so editing one helper only rebuilds helpers and shards that transitively depend on it.
#[derive(Debug, Clone)]
pub struct HelperGroup {
    pub crate_name: String,
    pub stems: Vec<String>,
    /// Direct dependency crate names (other `kumi_h_*` crates + `kumi_app_types` if present).
    pub dep_crates: Vec<String>,
    /// Transitive dependency crate names (needed by rustc `--extern` for cross-dir rlibs).
    pub all_dep_crates: Vec<String>,
}

/// Partition `app.helpers` into strongly connected components ordered topologically
/// (dependencies first). Acyclic helpers each compile into their own tiny `kumi_h_<stem>` rlib;
/// mutually recursive helpers compile together in one SCC crate.
pub fn helper_groups(app: &App) -> &[HelperGroup] {
    app.helper_groups.get_or_init(|| build_helper_groups(app))
}

fn build_helper_groups(app: &App) -> Vec<HelperGroup> {
    if app.helpers.is_empty() {
        return Vec::new();
    }
    let n = app.helpers.len();
    let idx_of: std::collections::BTreeMap<&str, usize> = app.helpers.iter().enumerate().map(|(i, (s, _))| (s.as_str(), i)).collect();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, (_, src)) in app.helpers.iter().enumerate() {
        let mut found = Vec::new();
        scan_helper_refs(src, &app.helpers, true, &mut found);
        for dep in found {
            if let Some(&j) = idx_of.get(dep.as_str())
                && j != i
                && !adj[i].contains(&j)
            {
                adj[i].push(j);
            }
        }
        adj[i].sort_unstable();
    }
    // Tarjan's SCC algorithm yields components in reverse topological order (dependencies first!).
    struct Tarjan<'a> {
        adj: &'a [Vec<usize>],
        index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        sccs: Vec<Vec<usize>>,
    }
    impl Tarjan<'_> {
        fn visit(&mut self, v: usize) {
            self.indices[v] = Some(self.index);
            self.lowlink[v] = self.index;
            self.index += 1;
            self.stack.push(v);
            self.on_stack[v] = true;
            for &w in &self.adj[v] {
                if self.indices[w].is_none() {
                    self.visit(w);
                    self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]);
                } else if self.on_stack[w] {
                    self.lowlink[v] = self.lowlink[v].min(self.indices[w].unwrap());
                }
            }
            if self.lowlink[v] == self.indices[v].unwrap() {
                let mut comp = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    comp.push(w);
                    if w == v {
                        break;
                    }
                }
                comp.sort_unstable();
                self.sccs.push(comp);
            }
        }
    }
    let mut tj = Tarjan { adj: &adj, index: 0, indices: vec![None; n], lowlink: vec![0; n], on_stack: vec![false; n], stack: Vec::new(), sccs: Vec::new() };
    for v in 0..n {
        if tj.indices[v].is_none() {
            tj.visit(v);
        }
    }
    let mut comp_of = vec![0usize; n];
    for (ci, comp) in tj.sccs.iter().enumerate() {
        for &v in comp {
            comp_of[v] = ci;
        }
    }
    let crate_names: Vec<String> = tj
        .sccs
        .iter()
        .map(|comp| {
            let mut stems: Vec<&str> = comp.iter().map(|&v| app.helpers[v].0.as_str()).collect();
            stems.sort_unstable();
            format!("kumi_h_{}", stems[0])
        })
        .collect();
    let mut groups: Vec<HelperGroup> = Vec::with_capacity(tj.sccs.len());
    for (ci, comp) in tj.sccs.iter().enumerate() {
        let mut stems: Vec<String> = comp.iter().map(|&v| app.helpers[v].0.clone()).collect();
        stems.sort();
        let mut direct_ids: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
        for &v in comp {
            for &w in &adj[v] {
                let dc = comp_of[w];
                if dc != ci {
                    direct_ids.insert(dc);
                }
            }
        }
        let mut dep_crates: Vec<String> = direct_ids.iter().map(|&dc| crate_names[dc].clone()).collect();
        let mut all_set: std::collections::BTreeSet<String> = dep_crates.iter().cloned().collect();
        for &dc in &direct_ids {
            for prev in &groups[dc].all_dep_crates {
                all_set.insert(prev.clone());
            }
        }
        if !app.shared_types.is_empty() {
            dep_crates.insert(0, TYPES_CRATE.to_string());
            all_set.insert(TYPES_CRATE.to_string());
        }
        groups.push(HelperGroup { crate_name: crate_names[ci].clone(), stems, dep_crates, all_dep_crates: all_set.into_iter().collect() });
    }
    groups
}

/// Generate the standalone `kumi_app_types` crate containing `types.toml` structs.
pub fn types_crate_code(app: &App) -> String {
    let mut o = format!(
        "//! Shared types (`types.toml`) of `{}`. Generated by kumi.\n#![forbid(unsafe_code, unused_must_use, unconditional_recursion, unconditional_panic, non_ascii_idents)]\n#![allow(dead_code, unused_imports, unused_parens)]\n\npub mod types {{\n    #[allow(unused_imports)]\n    use ::kumi_rt::prelude::*;\n",
        app.name
    );
    for t in &app.shared_types {
        emit_type_def(&mut o, t, "    ");
    }
    o.push_str("}\n");
    o
}

/// Generate a standalone helper crate (`kumi_h_<stem>`) for one `HelperGroup`.
pub fn helper_group_code(app: &App, g: &HelperGroup, all: &[HelperGroup]) -> String {
    let mut o = format!(
        "//! Helper crate `{}` of `{}`. Generated by kumi.\n#![forbid(unsafe_code, unused_must_use, unconditional_recursion, unconditional_panic, non_ascii_idents)]\n#![allow(dead_code, unused_imports, unused_parens)]\n\n",
        g.crate_name, app.name
    );
    for dep in &g.dep_crates {
        let _ = writeln!(o, "extern crate {dep};");
    }
    let types_import = if app.shared_types.is_empty() { "" } else { "\n        use ::kumi_app_types::types;" };
    let _ = writeln!(
        o,
        "\nmacro_rules! body_scope {{\n    () => {{\n        use ::kumi_rt::script::*;\n        use ::kumi_rt::script::{{{BODY_BLOCKED}}};\n{BODY_STD}\n        use crate::helpers;{types_import}\n    }};\n}}\n"
    );
    let helper_types_glob = if app.shared_types.is_empty() { "" } else { "\n        #[allow(unused_imports)]\n        use ::kumi_app_types::types::*;" };
    o.push_str("#[no_implicit_prelude]\npub mod helpers {\n");
    // Re-export direct helper dependencies so both `helpers::<dep>::*` and `super::<dep>::*` work.
    for dep in &g.dep_crates {
        if let Some(dg) = all.iter().find(|x| &x.crate_name == dep) {
            for ds in &dg.stems {
                let _ = writeln!(o, "    #[allow(unused_imports)]\n    pub use ::{dep}::helpers::{ds};");
            }
        }
    }
    for stem in &g.stems {
        let Some((_, src)) = app.helpers.iter().find(|(k, _)| k == stem) else { continue };
        let has_inner_doc = src.lines().any(|l| {
            let t = l.trim_start();
            t.starts_with("//!") || t.starts_with("#![")
        });
        if has_inner_doc {
            let _ = writeln!(o, "    #[no_implicit_prelude]\n    pub mod {stem} {{\n{src}\n        body_scope!();{helper_types_glob}\n    }}");
        } else {
            let path = app.root.join("helpers").join(format!("{stem}.rs"));
            let _ = writeln!(
                o,
                "    #[no_implicit_prelude]\n    pub mod {stem} {{\n        body_scope!();{helper_types_glob}\n        ::core::include!({});\n    }}",
                lit(&path.to_string_lossy())
            );
        }
    }
    o.push_str("}\n");
    o
}

fn shard_header(app: &App, label: &str, used: &std::collections::BTreeSet<String>) -> String {
    let mut o = format!(
        "//! {label} of `{}`. Generated by kumi.\n#![forbid(unsafe_code, unused_must_use, unconditional_recursion, unconditional_panic, non_ascii_idents)]\n#![allow(dead_code, unused_imports, unused_parens)]\n\n",
        app.name
    );
    let error_page_html = app.error_page.as_ref().map(|p| match &app.ui_css_href {
        Some(href) => inject_head(p, &format!("<link rel=\"stylesheet\" href=\"{href}\">")),
        None => p.clone(),
    });
    let _ = writeln!(
        o,
        "/// The app's layouts/error.html.\npub const ERROR_PAGE: Option<&str> = {};\n",
        match &error_page_html {
            Some(p) => format!("Some({})", lit(p)),
            None => "None".to_string(),
        }
    );
    if !app.shared_types.is_empty() {
        let _ = writeln!(o, "extern crate {TYPES_CRATE};");
    }
    if !used.is_empty() {
        let groups = helper_groups(app);
        let mut used_crates: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut reexports: Vec<(String, String)> = Vec::new();
        for g in groups {
            let mut hit = false;
            for stem in &g.stems {
                if used.contains(stem) {
                    hit = true;
                    reexports.push((g.crate_name.clone(), stem.clone()));
                }
            }
            if hit {
                used_crates.insert(g.crate_name.clone());
                for dc in &g.all_dep_crates {
                    used_crates.insert(dc.clone());
                }
            }
        }
        for c in &used_crates {
            if c != TYPES_CRATE {
                let _ = writeln!(o, "extern crate {c};");
            }
        }
        o.push_str("\n#[doc(hidden)]\npub mod __kumi_helpers {\n");
        for (c, stem) in reexports {
            let _ = writeln!(o, "    #[allow(unused_imports)]\n    pub use ::{c}::helpers::{stem};");
        }
        o.push_str("}\n");
    }
    let helper_import = if used.is_empty() { "" } else { "\n        use crate::__kumi_helpers as helpers;" };
    let types_import = if app.shared_types.is_empty() { "" } else { "\n        use ::kumi_app_types::types;" };
    let _ = writeln!(
        o,
        "\n/// What a script body can name besides its own generated types. Used at the top of each `body` module.\nmacro_rules! body_scope {{\n    () => {{\n        use ::kumi_rt::script::*;\n        use ::kumi_rt::script::{{{BODY_BLOCKED}}};\n{BODY_STD}{helper_import}{types_import}\n    }};\n}}\n"
    );
    o
}

/// Generate a standalone test binary for a single `helpers/<stem>_test.rs` unit-test file
/// (never included in `kumi build`). Compiling one unit per test file isolates failures so
/// one broken helper test file does not block the rest.
pub fn helper_test_unit_code(app: &App, stem: &str, src: &str, fns: &[String]) -> String {
    let used = used_helpers_for_test(app, stem, src);
    let mut o = shard_header(app, &format!("Helper unit tests (`helpers/{stem}_test.rs`)"), &used);
    // Strip standalone `#[test]` attributes since tests are dispatched through `kumi_rt::test::run_suite`.
    let cleaned = src.replace("#[test]", "");
    let short = stem.strip_suffix("_test").unwrap_or(stem);
    let list: Vec<String> = fns.iter().map(|f| format!("(\"helpers::{short}::{f}\", {f})")).collect();
    let helper_types_glob = if app.shared_types.is_empty() { "" } else { "\n        #[allow(unused_imports)]\n        use ::kumi_app_types::types::*;" };
    let _ = writeln!(
        o,
        "#[cfg(test)]\n#[no_implicit_prelude]\npub mod {stem} {{\n    pub mod tests {{\n{cleaned}\n        body_scope!();{helper_types_glob}\n        use ::std::{{assert, assert_eq, assert_ne, panic}};\n        pub const __KUMI_TESTS: &[(&str, fn())] = &[{}];\n    }}\n}}\n",
        list.join(", ")
    );
    let _ = writeln!(o, "#[cfg(test)]\nfn main() {{\n    ::kumi_rt::test::run_suite({stem}::tests::__KUMI_TESTS);\n}}");
    o
}

fn push_test_main(o: &mut String, entries: &[(String, String)]) {
    o.push_str("#[cfg(test)]\nfn main() {\n    ::kumi_rt::test::run_suite(&[\n");
    for (script, f) in entries {
        let _ = writeln!(o, "        (\"{script}::tests::{f}\", {script}::tests::{f}),");
    }
    o.push_str("    ]);\n}\n");
}

/// The scripts needed to compile `s` standalone: `s` itself, plus its `form` page if it
/// lives in the same shard (`form_again` calls `crate::<page>::*`).
pub fn script_deps<'a>(app: &'a App, s: &'a Spec) -> Vec<&'a Spec> {
    let mut out = vec![s];
    if let Some(page) = form_page(app, s)
        && page.shard == s.shard
        && page.name != s.name
    {
        out.push(page);
    }
    out
}

/// Generate a standalone unit for one script `s` (plus its `form` page if any) without
/// the crate-root `__kumi_test_consts` module, so the driver can hash the script body
/// alongside a precomputed hash of the shared test constants without copying/hashing
/// large `SCHEMA`/`APP_SEED` literals per script.
pub fn script_root_body_for(app: &App, s: &Spec, include_tests: bool, dynamic_bounds: bool, d: &mut Diags) -> String {
    let deps = script_deps(app, s);
    let used = used_helpers_for_specs(app, &deps);
    let mut o = shard_header(app, &format!("Script `{}/{}`", s.shard, s.name), &used);
    let mut entries = Vec::new();
    for dep in deps {
        let is_target = dep.name == s.name;
        let (code, tests) = script_module_inner(app, dep, include_tests && is_target, dynamic_bounds, include_tests, d);
        o.push_str(&code);
        o.push('\n');
        for f in tests {
            entries.push((dep.name.clone(), f));
        }
    }
    if include_tests {
        push_test_main(&mut o, &entries);
    }
    o
}

/// Generate a standalone unit for one script `s` (plus its `form` page if any).
/// When `include_tests` is true, only `s`'s own tests are emitted and registered in `main`.
pub fn script_root_for(app: &App, s: &Spec, include_tests: bool, dynamic_bounds: bool, d: &mut Diags) -> String {
    let mut o = script_root_body_for(app, s, include_tests, dynamic_bounds, d);
    if include_tests {
        let need_watch = s.examples.iter().any(|ex| !ex.pushes.is_empty());
        o.push_str(&test_consts_mod(app, need_watch));
    }
    o
}

/// The root file of one shard crate. When `include_tests` is true, emits test modules and
/// a `#[cfg(test)] fn main()` using `kumi_rt::test::run_suite`.
pub fn shard_code_for(app: &App, shard: &str, include_tests: bool, dynamic_bounds: bool, d: &mut Diags) -> String {
    let shard_specs: Vec<&Spec> = app.specs.iter().filter(|s| s.shard == shard).collect();
    let (mut o, entries) = shard_modules(app, shard, &shard_specs, include_tests, dynamic_bounds, d);
    if include_tests {
        push_test_main(&mut o, &entries);
    }
    o
}

/// Independent test modules can be compiled as libraries. Register exactly the
/// same functions, in the same order, in one runner for the entire shard.
pub fn test_part(app: &App, shard: &str, specs: &[&Spec], name: &str, main: &mut String, d: &mut Diags) -> String {
    let (o, entries) = shard_modules(app, shard, specs, true, true, d);
    for (script, f) in entries {
        let _ = writeln!(main, "        (\"{script}::tests::{f}\", {name}::{script}::tests::{f}),");
    }
    o
}

fn shard_modules(app: &App, shard: &str, shard_specs: &[&Spec], include_tests: bool, dynamic_bounds: bool, d: &mut Diags) -> (String, Vec<(String, String)>) {
    let used = used_helpers_for_specs(app, shard_specs);
    let mut o = shard_header(app, &format!("Shard `{shard}`"), &used);
    if include_tests {
        let need_watch = shard_specs.iter().any(|s| s.examples.iter().any(|ex| !ex.pushes.is_empty()));
        o.push_str(&test_consts_mod(app, need_watch));
    }
    let mut entries = Vec::new();
    for s in shard_specs {
        let (code, tests) = script_module_with(app, s, include_tests, dynamic_bounds, d);
        o.push_str(&code);
        o.push('\n');
        for f in tests {
            entries.push((s.name.clone(), f));
        }
    }
    (o, entries)
}

/// The root file of one shard crate without tests or `fn main()` (for `trace` / `kumi engines`,
/// keeping the full `call` / `parse` / `render` / `Debug` test surface).
pub fn shard_root(app: &App, shard: &str, d: &mut Diags) -> String {
    let shard_specs: Vec<&Spec> = app.specs.iter().filter(|s| s.shard == shard).collect();
    let used = used_helpers_for_specs(app, &shard_specs);
    let mut o = shard_header(app, &format!("Shard `{shard}`"), &used);
    let need_watch = shard_specs.iter().any(|s| s.examples.iter().any(|ex| !ex.pushes.is_empty()));
    o.push_str(&test_consts_mod(app, need_watch));
    for s in shard_specs {
        let (code, _) = script_module_inner(app, s, false, false, true, d);
        o.push_str(&code);
        o.push('\n');
    }
    o
}

/// Generate a single-crate whole-app source combining every shard inline with `main_rs`.
/// Used on cold release builds of small/medium apps to avoid intermediate shard `.rlib`
/// serialization/deserialization and compile all scripts + `main` in one `rustc` pass.
pub fn whole_app_rs(app: &App, shards: &[String], shard_modules: &[(String, String)], main_code: &str) -> String {
    let all_specs: Vec<&Spec> = app.specs.iter().filter(|s| shards.iter().any(|sh| sh == &s.shard)).collect();
    let used = used_helpers_for_specs(app, &all_specs);
    let mut o = shard_header(app, "Whole-app release", &used);
    for (shard, mod_body) in shard_modules {
        let _ = writeln!(o, "mod {} {{", shard_crate(shard));
        o.push_str(mod_body);
        o.push_str("}\n\n");
    }
    for line in main_code.lines() {
        if line.starts_with("//!") || line.starts_with("#![") {
            continue;
        }
        o.push_str(line);
        o.push('\n');
    }
    o
}

/// Extract only the script modules (`/// Generated from ...`) from a shard crate source so
/// `whole_app_rs` can inline them inside `mod shard_<name> { ... }` without regenerating them.
pub fn strip_shard_header(shard_src: &str) -> &str {
    shard_src.find("/// Generated from ").map_or(shard_src, |i| &shard_src[i..])
}

pub fn shard_crate(shard: &str) -> String {
    format!("shard_{shard}")
}

/// Only text bounds measure payload length. Numeric maxima are values, and files
/// have separate upload limits. Follow only types actually reached from HTTP inputs.
fn largest_text_input(s: &Spec) -> i64 {
    let mut pending = vec![s.input.as_slice()];
    let mut seen = std::collections::BTreeSet::new();
    let mut largest = 0;
    while let Some(fields) = pending.pop() {
        for f in fields {
            if f.ty == Ty::Text {
                largest = largest.max(f.max.unwrap_or(0));
            } else if let Some(name) = &f.obj
                && seen.insert(name)
                && let Some(t) = s.types.iter().find(|t| t.name == *name)
            {
                pending.push(&t.fields);
            }
        }
    }
    largest
}

/// `main.rs`: the routing table and the app definition.
pub fn main_rs(app: &App) -> String {
    let mut o = format!(
        "//! `{}`. Generated by kumi.\n#![forbid(unsafe_code)]\n#[allow(unused_imports)] // an app whose only route is `/` names no `Seg`\nuse ::kumi_rt::server::{{App, JobDef, Route, Seg, Static}};\n\n",
        app.name
    );
    let mut routes: Vec<&Spec> = app.specs.iter().filter(|s| s.kind != Kind::Job).collect();
    // Literal segments win over parameters.
    routes.sort_by_key(|s| (s.path.iter().map(|g| if matches!(g, Seg::Lit(_)) { 0u8 } else { 1 }).collect::<Vec<_>>(), s.id.clone()));
    o.push_str("static ROUTES: &[Route] = &[\n");
    for s in &routes {
        let segs: Vec<String> = s
            .path
            .iter()
            .map(|g| match g {
                crate::spec::Seg::Lit(l) => format!("Seg::Lit({})", lit(l)),
                crate::spec::Seg::Param(p) => format!("Seg::Param({})", lit(p)),
            })
            .collect();
        let m = format!("{}::{}", shard_crate(&s.shard), s.name);
        let live = if s.live { format!("Some({m}::topics)") } else { "None".to_string() };
        let _ = writeln!(
            o,
            "    Route {{ method: {}, path: &[{}], script: {}, actor: {}, doc: {}, handle: {m}::handle, live: {live}, shared: {} }},",
            lit(&s.method),
            segs.join(", "),
            lit(&s.id),
            lit(&s.actor.shown()),
            lit(&s.doc),
            // The page's own module has the last word: a render that shows the caller is never shared.
            if shared_live(app, s) { if s.json_page { "true".to_string() } else { format!("!{m}::SHOWS_ACTOR") } } else { "false".to_string() }
        );
    }
    o.push_str("];\n\nstatic JOBS: &[JobDef] = &[\n");
    for s in app.specs.iter().filter(|s| s.kind == Kind::Job) {
        let schedule = s.schedule.as_deref().map_or("None".to_string(), |t| format!("Some({})", lit(t)));
        let _ = writeln!(
            o,
            "    JobDef {{ script: {}, doc: {}, run: {}::{}::run_job, schedule: {schedule}, late: {} }},",
            lit(&s.id),
            lit(&s.doc),
            shard_crate(&s.shard),
            s.name,
            late_begin(s)
        );
    }
    o.push_str("];\n\n");
    let mut static_consts: Vec<(&std::path::Path, String)> = Vec::new();
    for (_, path, _) in &app.statics {
        if !static_consts.iter().any(|(p, _)| *p == path.as_path()) {
            let name = format!("STATIC_BYTES_{}", static_consts.len());
            let _ = writeln!(o, "static {name}: &[u8] = include_bytes!({});", lit(&path.to_string_lossy()));
            static_consts.push((path.as_path(), name));
        }
    }
    o.push_str("static STATICS: &[Static] = &[\n");
    for (url, path, ctype) in &app.statics {
        let const_name = static_consts.iter().find(|(p, _)| *p == path.as_path()).map(|(_, n)| n.as_str()).unwrap();
        let _ = writeln!(o, "    Static {{ path: {}, ctype: {}, body: {const_name} }},", lit(url), lit(ctype));
    }
    o.push_str("];\n\nstatic WATCH: &[(&str, &[&str])] = &[\n");
    o.push_str(&watch_rows(app));
    if ends_sessions(app) {
        // A server of this app is told of changes to the table of ended sessions as it is
        // told of what live pages watch, and checks every session cookie against it.
        let _ = writeln!(o, "    ({}, &[]),", lit(kumi_rt::run::SESSION_ENDS));
    }
    // An app whose scripts ask feature flags: its server keeps the flags table in memory and
    // is told of every change to it, as it is told of what live pages watch.
    let flags_table = app.specs.iter().find_map(|s| s.flags.clone());
    if let Some(table) = flags_table.as_ref().filter(|t| !watched(app).iter().any(|(w, _)| w == *t)) {
        let _ = writeln!(o, "    ({}, &[]),", lit(table));
    }
    let _ = writeln!(
        o,
        "];\n\nstatic MIGRATIONS: &[(&str, &str)] = &[{}];\n\nstatic APP: App = App {{ name: {}, database: {}, schema: {}, migrations: MIGRATIONS, routes: ROUTES, jobs: JOBS, watch: WATCH, statics: STATICS, error_page: {} }};\n",
        crate::migrate::load(&app.root).iter().map(|(n, sql)| format!("({}, {})", lit(n), lit(sql))).collect::<Vec<_>>().join(", "),
        lit(&app.name),
        lit(app.database.name()),
        lit(&app.schema),
        match &app.error_page {
            Some(p) => {
                let html = match &app.ui_css_href {
                    Some(href) => inject_head(p, &format!("<link rel=\"stylesheet\" href=\"{href}\">")),
                    None => p.clone(),
                };
                format!("Some({})", lit(&html))
            }
            None => "None".to_string(),
        }
    );
    // Apps whose scripts send requests to other servers say so before the server starts:
    // it refuses to start without the secrets they name.
    let mut declared = Vec::new();
    for s in &app.specs {
        for h in &s.http {
            declared.push(format!(
                "({}, {}, {}, {})",
                lit(&s.id),
                lit(&h.host),
                h.secret.as_ref().map_or("None".to_string(), |x| format!("Some({})", lit(x))),
                h.optional
            ));
            for (_, sec) in &h.json_secrets {
                declared.push(format!("({}, {}, Some({}), {})", lit(&s.id), lit(&h.host), lit(sec), h.optional));
            }
        }
    }
    // And apps whose scripts have rate limits hand them over the same way.
    let limits: Vec<String> = app.specs.iter().filter_map(|s| s.limit.as_ref().map(|l| format!("({}, {})", lit(&s.id), lit(l)))).collect();
    // Compute the exact capability bitmask this app declares so release LTO dead-strips
    // unused subsystems (worker/SMTP/schedules, files/multipart, live SSE, webhooks, rate limits, API keys).
    let mut caps = 0u32;
    if app.specs.iter().any(|s| s.kind == Kind::Job || !s.jobs.is_empty() || s.mail || s.http_later) {
        caps |= kumi_rt::server::CAP_WORKER;
    }
    if app.specs.iter().any(|s| s.mail) {
        caps |= kumi_rt::server::CAP_MAIL;
    }
    if app.specs.iter().any(|s| s.http_later || !s.http.is_empty()) {
        caps |= kumi_rt::server::CAP_HTTP;
    }
    if app.specs.iter().any(|s| s.files || s.file_out.is_some() || s.input.iter().any(|f| f.ty == Ty::File)) {
        caps |= kumi_rt::server::CAP_FILES;
    }
    if app.specs.iter().any(|s| s.live) {
        caps |= kumi_rt::server::CAP_LIVE;
    }
    if app.specs.iter().any(|s| s.webhook.is_some()) {
        caps |= kumi_rt::server::CAP_WEBHOOK;
    }
    if !limits.is_empty() {
        caps |= kumi_rt::server::CAP_RATELIMIT;
    }
    if app.api_keys.is_some() {
        caps |= kumi_rt::server::CAP_APIKEY;
    }
    if !app.jwt.is_empty() {
        caps |= kumi_rt::server::CAP_JWT;
    }
    if app.specs.iter().any(|s| s.kind == Kind::Page && uses_ui(app, s)) {
        caps |= kumi_rt::server::CAP_UI;
    }
    let cached_routes: Vec<&Spec> = routes.iter().copied().filter(|s| s.cache.is_some()).collect();
    if !cached_routes.is_empty() {
        caps |= kumi_rt::server::CAP_CACHE;
    }
    const WORKER_MAIL: u32 = kumi_rt::server::CAP_WORKER | kumi_rt::server::CAP_MAIL;
    const UI_CACHE: u32 = kumi_rt::server::CAP_UI | kumi_rt::server::CAP_CACHE;
    const FILES_CACHE: u32 = kumi_rt::server::CAP_FILES | kumi_rt::server::CAP_CACHE;
    let mut start = if app.database == Database::Sqlite {
        match caps {
            0 => "::kumi_rt::server::serve_sqlite_core(&APP)".to_string(),
            kumi_rt::server::CAP_LIVE => "::kumi_rt::server::serve_sqlite_live(&APP)".to_string(),
            kumi_rt::server::CAP_WORKER => "::kumi_rt::server::serve_sqlite_worker(&APP)".to_string(),
            WORKER_MAIL => "::kumi_rt::server::serve_sqlite_worker_mail(&APP)".to_string(),
            kumi_rt::server::CAP_CACHE => "::kumi_rt::server::serve_sqlite_cache(&APP)".to_string(),
            kumi_rt::server::CAP_UI => "::kumi_rt::server::serve_sqlite_ui(&APP)".to_string(),
            UI_CACHE => "::kumi_rt::server::serve_sqlite_ui_cache(&APP)".to_string(),
            FILES_CACHE => "::kumi_rt::server::serve_sqlite_files_cache(&APP)".to_string(),
            _ => format!("::kumi_rt::server::serve_sqlite_caps::<{caps}>(&APP)"),
        }
    } else {
        format!("::kumi_rt::server::serve_caps::<{caps}>(&APP)")
    };
    // An app that takes or keeps files says which script takes what, so that the server
    // reads no more of an upload than its script would take, and has a place for files.
    if app.specs.iter().any(|s| s.files || s.input.iter().any(|f| f.ty == Ty::File)) {
        let fields: Vec<String> = app
            .specs
            .iter()
            .flat_map(|s| s.input.iter().filter(|f| f.ty == Ty::File).map(move |f| (s, f)))
            .map(|(s, f)| {
                format!("({}, {}, {}, {})", lit(&s.id), lit(&f.name), f.max_bytes.unwrap_or(0), if f.list { f.max_items.unwrap_or(1).max(1) } else { 1 })
            })
            .collect();
        let _ = writeln!(o, "static FILES: &[(&str, &str, i64, usize)] = &[{}];\n", fields.join(", "));
        // The app's sign-in page too: a browser that posts a form with files and is not
        // signed in is sent there before the form is read.
        let sign_in = app.login.as_deref().map(|l| format!("::kumi_rt::files::sign_in_page({});\n        ", lit(l))).unwrap_or_default();
        let keeps = if app.specs.iter().any(|s| s.files) { "::kumi_rt::files::declare_keeps(true);\n        " } else { "" };
        start = format!("::kumi_rt::files::declare(FILES).and_then(|()| {{\n        {keeps}{sign_in}{start}\n    }})");
    }
    // What the specs say about recording a call's input: `record`, and the secret inputs.
    let records: Vec<String> = app
        .specs
        .iter()
        .filter(|s| s.record.is_some() || s.input.iter().any(|f| f.secret))
        .map(|s| {
            let secret: Vec<String> = s.input.iter().filter(|f| f.secret).map(|f| lit(&f.name)).collect();
            format!("({}, {}, &[{}])", lit(&s.id), s.record.map_or(-1, |r| r as i8), secret.join(", "))
        })
        .collect();
    if !records.is_empty() {
        let _ = writeln!(o, "static RECORDS: &[(&str, i8, &[&str])] = &[{}];\n", records.join(", "));
        start = format!("::kumi_rt::replay::declare(RECORDS).and_then(|()| {start})");
    }
    if !limits.is_empty() {
        let _ = writeln!(o, "static LIMITS: &[(&str, &str)] = &[{}];\n", limits.join(", "));
        start = format!("::kumi_rt::ratelimit::declare(LIMITS).and_then(|()| {start})");
        let exempt: Vec<String> = app
            .specs
            .iter()
            .filter(|s| !s.limit_unless_role.is_empty())
            .map(|s| format!("({}, &[{}])", lit(&s.id), s.limit_unless_role.iter().map(|r| lit(r)).collect::<Vec<_>>().join(", ")))
            .collect();
        if !exempt.is_empty() {
            let _ = writeln!(o, "static LIMIT_EXEMPT: &[(&str, &[&str])] = &[{}];\n", exempt.join(", "));
            start = format!("{{\n        ::kumi_rt::ratelimit::declare_exempt(LIMIT_EXEMPT);\n        {start}\n    }}");
        }
        let buckets: Vec<String> =
            app.specs.iter().filter_map(|s| s.limit_bucket.as_deref().map(|b| format!("({}, {})", lit(&s.id), lit(&format!("bucket:{b}"))))).collect();
        if !buckets.is_empty() {
            let _ = writeln!(o, "static LIMIT_BUCKETS: &[(&str, &str)] = &[{}];\n", buckets.join(", "));
            start = format!("{{\n        ::kumi_rt::ratelimit::declare_buckets(LIMIT_BUCKETS);\n        {start}\n    }}");
        }
    }
    let largest = routes.iter().map(|s| largest_text_input(s)).max().unwrap_or(0);
    let max_body = largest.saturating_add(256 << 10).min(64 << 20) as usize;
    if max_body > kumi_rt::server::DEFAULT_MAX_BODY {
        start = format!("{{\n        ::kumi_rt::server::declare_max_body({max_body});\n        {start}\n    }}");
    }
    if let Some(info) = &app.app_info {
        let _ = writeln!(o, "static APP_INFO: &str = {};\n", lit(info));
        start = format!("{{\n        ::kumi_rt::server::declare_app_info(APP_INFO);\n        {start}\n    }}");
    }
    if !app.needs_secret() {
        start = format!("{{\n        ::kumi_rt::server::declare_needs_secret(false);\n        {start}\n    }}");
    }
    let route_timeouts: Vec<String> =
        app.specs.iter().filter(|s| s.kind != Kind::Job).filter_map(|s| s.job_timeout_secs.map(|secs| format!("({}, {secs})", lit(&s.id)))).collect();
    if !route_timeouts.is_empty() {
        let _ = writeln!(o, "static ROUTE_TIMEOUTS: &[(&str, u64)] = &[{}];\n", route_timeouts.join(", "));
        start = format!("{{\n        ::kumi_rt::server::declare_route_timeouts(ROUTE_TIMEOUTS);\n        {start}\n    }}");
    }
    let jwt_skip_query: Vec<String> = app.specs.iter().filter(|s| s.kind != Kind::Job && s.jwt_skip_query).map(|s| lit(&s.id)).collect();
    if !jwt_skip_query.is_empty() {
        let _ = writeln!(o, "static JWT_SKIP_QUERY: &[&str] = &[{}];\n", jwt_skip_query.join(", "));
        start = format!("{{\n        ::kumi_rt::server::declare_jwt_skip_query(JWT_SKIP_QUERY);\n        {start}\n    }}");
    }
    let job_policies: Vec<String> = app
        .specs
        .iter()
        .filter(|s| s.kind == Kind::Job && (s.job_retry.is_some() || s.job_timeout_secs.is_some() || s.job_concurrency.is_some()))
        .map(|s| {
            let max_attempts = s.job_retry.as_ref().map_or(5, |r| r.max_attempts);
            let backoff_ms = s.job_retry.as_ref().map_or(1_000, |r| r.backoff_ms);
            let max_backoff_ms = s.job_retry.as_ref().map_or(1_024_000, |r| r.max_backoff_ms);
            let timeout_secs = s.job_timeout_secs.map_or("None".to_string(), |t| format!("Some({t})"));
            let conc_limit = s.job_concurrency.as_ref().map_or("None".to_string(), |c| format!("Some({})", c.limit));
            format!(
                "::kumi_rt::worker::JobPolicy {{ script: {}, max_attempts: {max_attempts}, backoff_ms: {backoff_ms}, max_backoff_ms: {max_backoff_ms}, timeout_secs: {timeout_secs}, conc_limit: {conc_limit} }}",
                lit(&s.id)
            )
        })
        .collect();
    if !job_policies.is_empty() {
        let _ = writeln!(o, "static JOB_POLICIES: &[::kumi_rt::worker::JobPolicy] = &[\n    {},\n];\n", job_policies.join(",\n    "));
        start = format!("{{\n        ::kumi_rt::worker::declare_job_policies(JOB_POLICIES);\n        {start}\n    }}");
    }
    if !declared.is_empty() {
        let _ = writeln!(o, "static HTTP: &[(&str, &str, Option<&str>, bool)] = &[{}];\n", declared.join(", "));
        start = format!("::kumi_rt::outbound::declare_optional(HTTP).and_then(|()| {start})");
    }
    // And apps whose scripts take signed webhooks: the server refuses to start without their secrets
    // unless `optional = true` is set on the webhook.
    let hooks: Vec<String> = app.specs.iter().filter_map(|s| s.webhook.as_ref().map(|h| format!("({}, {})", h.rust(&s.id), h.optional))).collect();
    if !hooks.is_empty() {
        let _ = writeln!(o, "static WEBHOOKS: &[(::kumi_rt::webhook::Webhook, bool)] = &[\n    {},\n];\n", hooks.join(",\n    "));
        start = format!("::kumi_rt::webhook::declare_with_optional(WEBHOOKS).and_then(|()| {start})");
    }
    // An app that takes API keys says how a key becomes a caller before the server starts.
    if let Some((query, used, headers)) = &app.api_keys {
        let hdrs: Vec<String> = headers.iter().map(|h| lit(h)).collect();
        start = format!(
            "{{\n        ::kumi_rt::apikey::declare_with_headers({}, {}, &[{}]);\n        {start}\n    }}",
            lit(&crate::spec::key_sql(query)),
            used.as_ref().map_or("None".to_string(), |u| format!("Some({})", lit(&crate::spec::key_sql(u)))),
            hdrs.join(", ")
        );
    }
    if !app.jwt.is_empty() {
        let opt_lit = |o: &Option<String>| o.as_deref().map_or("None".to_string(), |s| format!("Some({})", lit(s)));
        let items: Vec<String> = app
            .jwt
            .iter()
            .map(|jwt| {
                let q_lit = jwt.query.as_deref().map_or("None".to_string(), |q| format!("Some({})", lit(&crate::spec::jwt_sql(q))));
                format!(
                    "::kumi_rt::jwt::JwtDecl {{\n        jwks_url: {},\n        jwks_url_env: {},\n        issuer: {},\n        issuer_env: {},\n        audience: {},\n        audience_env: {},\n        role: {},\n        role_claim: {},\n        query: {q_lit},\n        resource_metadata: {},\n        optional: {},\n    }}",
                    opt_lit(&jwt.jwks_url),
                    opt_lit(&jwt.jwks_url_env),
                    opt_lit(&jwt.issuer),
                    opt_lit(&jwt.issuer_env),
                    opt_lit(&jwt.audience),
                    opt_lit(&jwt.audience_env),
                    lit(&jwt.role),
                    opt_lit(&jwt.role_claim),
                    opt_lit(&jwt.resource_metadata),
                    jwt.optional,
                )
            })
            .collect();
        let _ = writeln!(o, "static JWT_PROVIDERS: &[::kumi_rt::jwt::JwtDecl] = &[\n    {},\n];\n", items.join(",\n    "));
        start = format!("{{\n        ::kumi_rt::jwt::declare_all(JWT_PROVIDERS);\n        {start}\n    }}");
    }
    if let Some(table) = &flags_table {
        start = format!("{{\n        ::kumi_rt::flags::declare({});\n        {start}\n    }}", lit(table));
    }
    let cors_routes: Vec<String> = routes
        .iter()
        .filter(|s| !s.cors.is_empty() || s.cors_origins_env.is_some())
        .map(|s| {
            let env_lit = s.cors_origins_env.as_deref().map_or("None".to_string(), |v| format!("Some({})", lit(v)));
            format!(
                "({}, ::kumi_rt::server::CorsPolicy {{ origins: &[{}], origins_env: {env_lit}, headers: &[{}], max_age: {} }})",
                lit(&s.id),
                s.cors.iter().map(|o| lit(o)).collect::<Vec<_>>().join(", "),
                s.cors_headers.iter().map(|h| lit(h)).collect::<Vec<_>>().join(", "),
                s.cors_max_age
            )
        })
        .collect();
    if !cors_routes.is_empty() {
        let _ = writeln!(o, "static CORS_ROUTES: &[(&str, ::kumi_rt::server::CorsPolicy)] = &[{}];\n", cors_routes.join(", "));
        start = format!("{{\n        ::kumi_rt::server::declare_cors_policies(CORS_ROUTES);\n        {start}\n    }}");
    }
    if let Some(c) = &app.cors {
        let env_lit = c.origins_env.as_deref().map_or("None".to_string(), |v| format!("Some({})", lit(v)));
        let _ = writeln!(
            o,
            "static DEFAULT_CORS: ::kumi_rt::server::CorsPolicy = ::kumi_rt::server::CorsPolicy {{ origins: &[{}], origins_env: {env_lit}, headers: &[{}], max_age: {} }};\n",
            c.origins.iter().map(|o| lit(o)).collect::<Vec<_>>().join(", "),
            c.headers.iter().map(|h| lit(h)).collect::<Vec<_>>().join(", "),
            c.max_age
        );
        start = format!("{{\n        ::kumi_rt::server::declare_default_cors(DEFAULT_CORS);\n        {start}\n    }}");
    }
    let json_pages: Vec<String> = routes.iter().filter(|s| s.json_page).map(|s| lit(&s.id)).collect();
    if !json_pages.is_empty() {
        let _ = writeln!(o, "static JSON_PAGES: &[&str] = &[{}];\n", json_pages.join(", "));
        start = format!("{{\n        ::kumi_rt::server::declare_json_pages(JSON_PAGES);\n        {start}\n    }}");
    }
    let sse_routes: Vec<String> = routes.iter().filter(|s| s.sse_action).map(|s| lit(&s.id)).collect();
    if !sse_routes.is_empty() {
        let _ = writeln!(o, "static SSE_ROUTES: &[&str] = &[{}];\n", sse_routes.join(", "));
        start = format!("{{\n        ::kumi_rt::server::declare_sse_routes::<{caps}>(SSE_ROUTES);\n        {start}\n    }}");
    }
    if let Some(loc) = &app.locale {
        let tz = loc.time_zone.as_deref().map_or("None".to_string(), |z| format!("Some({}.to_string())", lit(z)));
        start = format!(
            "{{\n        ::kumi_rt::fmt::set_locale(::kumi_rt::fmt::Locale {{ time_zone: {tz}, decimal: {}.to_string(), thousands: {}.to_string(), currency_prefix: {}.to_string(), currency_suffix: {}.to_string(), date_format: {}.to_string() }});\n        {start}\n    }}",
            lit(&loc.decimal),
            lit(&loc.thousands),
            lit(&loc.currency_prefix),
            lit(&loc.currency_suffix),
            lit(&loc.date_format),
        );
    }
    if app.error_envelope_message {
        start = format!("{{\n        ::kumi_rt::http::set_error_envelope_message(true);\n        {start}\n    }}");
    }
    if let Some(secs) = app.session_max_age {
        start = format!("{{\n        ::kumi_rt::http::set_session_max_age_secs({secs});\n        {start}\n    }}");
    }
    if let Some(secs) = app.session_idle_timeout {
        start = format!("{{\n        ::kumi_rt::http::set_session_idle_secs({secs});\n        {start}\n    }}");
    }
    if app.external_migrations || app.runtime_schema.is_some() || !app.live_triggers {
        let rs = app.runtime_schema.as_deref().map_or("None".to_string(), |s| format!("Some({})", lit(s)));
        start = format!("{{\n        ::kumi_rt::db::configure_db_full({}, {rs}, {});\n        {start}\n    }}", app.external_migrations, app.live_triggers);
    }
    if app.schedules_default_off {
        start = format!("{{\n        ::kumi_rt::sched::set_default_off(true);\n        {start}\n    }}");
    }
    if !cached_routes.is_empty() {
        let items: Vec<String> = cached_routes
            .iter()
            .map(|s| {
                let tables: Vec<String> = if s.cache.as_ref().is_some_and(|c| c.watch) { s.reads.iter().map(|t| lit(t)).collect() } else { Vec::new() };
                let bucket_secs = s.cache.as_ref().map_or(0, |c| c.bucket_secs);
                let tz = s.cache.as_ref().and_then(|c| c.tz.as_deref()).map_or("None".to_string(), |z| format!("Some({})", lit(z)));
                let roles_slice = match &s.actor {
                    ActorRule::Roles(rs) => {
                        let items: Vec<String> = rs.iter().map(|r| lit(r)).collect();
                        format!("&[{}]", items.join(", "))
                    }
                    ActorRule::User | ActorRule::Key | ActorRule::Public => "&[]".to_string(),
                };
                let scope = match s.cache.as_ref().map(|c| c.mode) {
                    Some(CacheMode::Shared) => format!("::kumi_rt::cache::CacheScope::Shared({roles_slice})"),
                    Some(CacheMode::PerActor) => format!("::kumi_rt::cache::CacheScope::PerActor({roles_slice})"),
                    _ => "::kumi_rt::cache::CacheScope::Public".to_string(),
                };
                format!(
                    "::kumi_rt::cache::CacheSpec {{ script: {}, tables: &[{}], bucket_secs: {bucket_secs}, tz: {tz}, scope: {scope} }}",
                    lit(&s.id),
                    tables.join(", ")
                )
            })
            .collect();
        let _ = writeln!(o, "static CACHE_ROUTES: &[::kumi_rt::cache::CacheSpec] = &[\n    {},\n];\n", items.join(",\n    "));
        start = format!("{{\n        ::kumi_rt::cache::declare(CACHE_ROUTES);\n        {start}\n    }}");
    }
    const BUILTIN_CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; base-uri 'none'; form-action 'self'";
    let route_headers: Vec<String> = routes
        .iter()
        .filter(|s| !s.headers.is_empty() || s.frame_ancestors.is_some() || s.sandbox || crate::spec::page_csp(app, s).is_some())
        .map(|s| {
            let mut merged: Vec<(String, String)> = if s.sandbox { crate::spec::sandbox_headers(app, s) } else { Vec::new() };
            let is_html = s.kind == Kind::Page && s.file_out.is_none() && s.redirect.is_none() && !s.sandbox;
            let per_page_csp = if is_html { crate::spec::page_csp(app, s) } else { None };
            if is_html {
                let base_csp = per_page_csp.as_deref().or(app.security_csp.as_deref()).unwrap_or(BUILTIN_CSP);
                if let Some(ancestors) = &s.frame_ancestors {
                    if ancestors.len() == 1 && ancestors[0] == "'none'" {
                        merged.push(("x-frame-options".to_string(), "DENY".to_string()));
                    } else if ancestors.len() == 1 && ancestors[0] == "'self'" {
                        merged.push(("x-frame-options".to_string(), "SAMEORIGIN".to_string()));
                    } else {
                        // Empty string tells net::encode_head_of to omit the default X-Frame-Options: DENY.
                        merged.push(("x-frame-options".to_string(), String::new()));
                    }
                    merged.push(("content-security-policy".to_string(), format!("{base_csp}; frame-ancestors {}", ancestors.join(" "))));
                } else if per_page_csp.is_some() {
                    merged.push(("content-security-policy".to_string(), base_csp.to_string()));
                }
            }
            for (k, v) in &s.headers {
                if let Some(slot) = merged.iter_mut().find(|(ek, _)| ek.eq_ignore_ascii_case(k)) {
                    slot.1 = v.clone();
                } else {
                    merged.push((k.clone(), v.clone()));
                }
            }
            let pairs: Vec<String> = merged.iter().map(|(k, v)| format!("({}, {})", lit(k), lit(v))).collect();
            format!("({}, &[{}])", lit(&s.id), pairs.join(", "))
        })
        .collect();
    if !route_headers.is_empty() {
        let route_csp_has_env = route_headers.iter().any(|h| h.contains("${"));
        let _ = writeln!(o, "static ROUTE_HEADERS: &[(&str, &[(&str, &str)])] = &[{}];\n", route_headers.join(", "));
        if route_csp_has_env {
            start = format!("::kumi_rt::server::declare_headers_resolved(ROUTE_HEADERS).and_then(|()| {start})");
        } else {
            start = format!("{{\n        ::kumi_rt::server::declare_headers(ROUTE_HEADERS);\n        {start}\n    }}");
        }
    }
    // What a call can leave to be stored with its commit: only an app that has some of it
    // carries the code that stores it.
    if caps & (kumi_rt::server::CAP_WORKER | kumi_rt::server::CAP_MAIL | kumi_rt::server::CAP_HTTP | kumi_rt::server::CAP_FILES) != 0 || ends_sessions(app) {
        start = format!("{{\n        ::kumi_rt::run::declare_effects();\n        {start}\n    }}");
    }
    if app.specs.iter().any(|s| s.mail) {
        start = format!("{{\n        ::kumi_rt::worker::declare_uses_mail();\n        {start}\n    }}");
    }
    if !app.headers.is_empty() {
        let pairs: Vec<String> = app.headers.iter().map(|(k, v)| format!("({}, {})", lit(k), lit(v))).collect();
        let _ = writeln!(o, "static APP_HEADERS: &[(&str, &str)] = &[{}];\n", pairs.join(", "));
        start = format!("{{\n        ::kumi_rt::net::set_app_headers(APP_HEADERS);\n        {start}\n    }}");
    }
    if app.specs.iter().any(|s| s.crypto) {
        start = format!("::kumi_rt::crypto::configure(std::env::var(\"KUMI_DEV\").is_ok_and(|v| v == \"1\")).and_then(|()| {start})");
    }
    let csp_has_env = app.security_csp.as_deref().is_some_and(|s| s.contains("${")) || app.security_dev_csp.as_deref().is_some_and(|s| s.contains("${"));
    if csp_has_env {
        match (&app.security_csp, &app.security_dev_csp) {
            (Some(prod), Some(dev_csp)) => {
                start = format!(
                    "{{\n        #[cfg(debug_assertions)]\n        let r = if std::env::var(\"KUMI_DEV\").is_ok_and(|v| v == \"1\") {{\n            ::kumi_rt::net::set_default_csp_template({})\n        }} else {{\n            ::kumi_rt::net::set_default_csp_template({})\n        }};\n        #[cfg(not(debug_assertions))]\n        let r = ::kumi_rt::net::set_default_csp_template({});\n        r\n    }}.and_then(|()| {start})",
                    lit(dev_csp),
                    lit(prod),
                    lit(prod)
                );
            }
            (None, Some(dev_csp)) => {
                start = format!(
                    "{{\n        #[cfg(debug_assertions)]\n        let r = if std::env::var(\"KUMI_DEV\").is_ok_and(|v| v == \"1\") {{\n            ::kumi_rt::net::set_default_csp_template({})\n        }} else {{\n            Ok(())\n        }};\n        #[cfg(not(debug_assertions))]\n        let r = Ok(());\n        r\n    }}.and_then(|()| {start})",
                    lit(dev_csp)
                );
            }
            (Some(csp), None) => {
                start = format!("::kumi_rt::net::set_default_csp_template({}).and_then(|()| {start})", lit(csp));
            }
            (None, None) => {}
        }
    } else {
        match (&app.security_csp, &app.security_dev_csp) {
            (Some(prod), Some(dev_csp)) => {
                start = format!(
                    "{{\n        #[cfg(debug_assertions)]\n        if std::env::var(\"KUMI_DEV\").is_ok_and(|v| v == \"1\") {{\n            ::kumi_rt::net::set_default_csp({});\n        }} else {{\n            ::kumi_rt::net::set_default_csp({});\n        }}\n        #[cfg(not(debug_assertions))]\n        ::kumi_rt::net::set_default_csp({});\n        {start}\n    }}",
                    lit(dev_csp),
                    lit(prod),
                    lit(prod)
                );
            }
            (None, Some(dev_csp)) => {
                start = format!(
                    "{{\n        #[cfg(debug_assertions)]\n        if std::env::var(\"KUMI_DEV\").is_ok_and(|v| v == \"1\") {{\n            ::kumi_rt::net::set_default_csp({});\n        }}\n        {start}\n    }}",
                    lit(dev_csp)
                );
            }
            (Some(csp), None) => {
                start = format!("{{\n        ::kumi_rt::net::set_default_csp({});\n        {start}\n    }}", lit(csp));
            }
            (None, None) => {}
        }
    }
    if let Some(ua) = &app.default_user_agent {
        start = format!("{{\n        ::kumi_rt::outbound::set_default_user_agent({});\n        {start}\n    }}", lit(ua));
    }
    if let Some(lang) = &app.ui_lang {
        start = format!("{{\n        ::kumi_rt::http::set_lang({});\n        {start}\n    }}", lit(lang));
    }
    if !app.messages.is_empty() {
        let pairs: Vec<String> = app.messages.iter().map(|(k, v)| format!("({}, {})", lit(k), lit(v))).collect();
        let _ = writeln!(o, "static MESSAGES: &[(&str, &str)] = &[{}];\n", pairs.join(", "));
        start = format!("{{\n        ::kumi_rt::http::declare_messages(MESSAGES);\n        {start}\n    }}");
    }
    let meta_routes: Vec<String> = routes.iter().filter(|s| s.request_meta).map(|s| lit(&s.id)).collect();
    if !meta_routes.is_empty() {
        let _ = writeln!(o, "static REQUEST_META: &[&str] = &[{}];\n", meta_routes.join(", "));
        start = format!("{{\n        ::kumi_rt::server::declare_request_meta(REQUEST_META);\n        {start}\n    }}");
    }
    let meta_ip_routes: Vec<String> = routes.iter().filter(|s| s.request_meta_ip).map(|s| lit(&s.id)).collect();
    if !meta_ip_routes.is_empty() {
        let _ = writeln!(o, "static REQUEST_META_IP: &[&str] = &[{}];\n", meta_ip_routes.join(", "));
        start = format!("{{\n        ::kumi_rt::server::declare_request_meta_ip(REQUEST_META_IP);\n        {start}\n    }}");
    }
    let cookie_routes: Vec<String> = routes
        .iter()
        .filter(|s| !s.cookies.is_empty())
        .map(|s| {
            let ns: Vec<String> = s.cookies.iter().map(|n| lit(n)).collect();
            format!("({}, &[{}])", lit(&s.id), ns.join(", "))
        })
        .collect();
    if !cookie_routes.is_empty() {
        let _ = writeln!(o, "static ROUTE_COOKIES: &[(&str, &[&str])] = &[{}];\n", cookie_routes.join(", "));
        start = format!("{{\n        ::kumi_rt::server::declare_cookies(ROUTE_COOKIES);\n        {start}\n    }}");
    }
    if app.database == Database::Sqlite {
        let fast_writes: Vec<String> = routes
            .iter()
            .filter(|s| {
                writes_anything(s)
                    && !late_begin(s)
                    && !s.files
                    && !s.session
                    && !s.sse_action
                    && s.cookies.is_empty()
                    && s.file_out.is_none()
                    && s.input.iter().all(|f| f.ty != Ty::File)
            })
            .map(|s| lit(&s.id))
            .collect();
        if !fast_writes.is_empty() {
            let _ = writeln!(o, "static FAST_WRITES: &[&str] = &[{}];\n", fast_writes.join(", "));
            start = format!("{{\n        ::kumi_rt::server::declare_fast_writes(FAST_WRITES);\n        {start}\n    }}");
        }
    }
    // What a release carries besides the server: each part it names is linked, and nothing else is.
    // A TLS client is a megabyte, so error reporting comes by itself only where there is one.
    let ops = &app.ops;
    let has_tls = app.database == Database::Postgres || caps & (kumi_rt::server::CAP_MAIL | kumi_rt::server::CAP_HTTP | kumi_rt::server::CAP_JWT) != 0;
    let part = |on: bool, path: &str| if on { format!("Some({path})") } else { "None".to_string() };
    let parts = format!(
        "::kumi_rt::server::Cold {{ setup: ::kumi_rt_cold::setup::{}, dashboard: {}, replay: {}, errors: {}, call_log: {}, dev_static: {} }}",
        match (app.external_migrations, app.database) {
            (true, _) => "prepare_keeping",
            (false, Database::Postgres) => "prepare_own",
            (false, Database::Sqlite) => "prepare_sqlite",
        },
        part(ops.dashboard, "::kumi_rt_cold::dash::handle"),
        part(ops.replays(), "::kumi_rt_cold::replay_run::cli_run"),
        part(ops.errors || has_tls, "::kumi_rt::errors::start"),
        part(ops.logs_calls(), "&::kumi_rt::calls::CODE"),
        part(!app.statics.is_empty(), "::kumi_rt::etag::dev_static_file"),
    );
    // Live pages compare checksums on every push, and what speaks TLS has the fast one linked.
    let fast_checksum = if has_tls || ops.errors || caps & kumi_rt::server::CAP_LIVE != 0 {
        "\n    #[cfg(kumi_split_cold)]\n    ::kumi_rt::checksum::accelerate();"
    } else {
        ""
    };
    let _ = writeln!(
        o,
        "fn main() {{\n    #[cfg(kumi_split_cold)]\n    ::kumi_rt::server::set_cold({parts});{fast_checksum}\n    if let Err(e) = {start} {{\n        eprintln!(\"kumi: {{e}}\");\n        std::process::exit(1);\n    }}\n}}"
    );
    o
}

/// What a body can use, as a short summary: `kumi show <script>`.
pub fn interface(app: &App, s: &Spec) -> String {
    let mut o = String::new();
    let route: String = s
        .path
        .iter()
        .map(|g| match g {
            Seg::Lit(l) => format!("/{l}"),
            Seg::Param(p) => format!("/:{p}"),
        })
        .collect();
    let actor = if s.kind == Kind::Job { "none (job)".to_string() } else { s.actor.shown() };
    let _ = match s.kind {
        Kind::Job => match &s.schedule {
            Some(t) => writeln!(o, "// {} · job · schedule: {t}", s.id),
            None => writeln!(o, "// {} · job", s.id),
        },
        _ => writeln!(o, "// {} · {} {} · actor: {actor}", s.id, s.method, if route.is_empty() { "/" } else { &route }),
    };
    if s.kind == Kind::Job {
        if let Some(r) = &s.job_retry {
            let _ = writeln!(o, "// retry: max {} attempts, backoff {}ms..={}ms", r.max_attempts, r.backoff_ms, r.max_backoff_ms);
        }
        if let Some(t) = s.job_timeout_secs {
            let _ = writeln!(o, "// timeout: {t}s");
        }
        if let Some(c) = &s.job_concurrency {
            match &c.key_field {
                Some(k) => {
                    let _ = writeln!(o, "// concurrency: limit {} per input.{k}", c.limit);
                }
                None => {
                    let _ = writeln!(o, "// concurrency: limit {}", c.limit);
                }
            }
        }
        if !s.steps.is_empty() {
            let _ = writeln!(o, "// steps: {}", s.steps.join(" -> "));
        }
    }
    if let Some(l) = &s.limit {
        let _ = writeln!(o, "// limit: {l}   (over it the caller gets 429 `rate_limited` with Retry-After; the body does not run)");
    }
    let fields = |v: Vec<String>| if v.is_empty() { "{}".to_string() } else { format!("{{ {} }}", v.join(", ")) };
    let _ = writeln!(o, "struct Input {}", fields(s.input.iter().map(|f| format!("{}: {}", f.name, f.rust())).collect()));
    let out: Vec<String> = s
        .output
        .iter()
        .map(|f| {
            let t = match &f.ty {
                OutTy::Scalar(ty, opt) => ty.rust(*opt),
                OutTy::Row(q) => output_row_name(s, q),
                OutTy::OptRow(q) => format!("Option<{}>", output_row_name(s, q)),
                OutTy::Rows(q) => format!("Vec<{}>", output_row_name(s, q)),
                OutTy::List(item) => list_rust(*item),
                OutTy::Obj(name, false) => name.clone(),
                OutTy::Obj(name, true) => format!("Option<{name}>"),
                OutTy::Objs(name) => format!("Vec<{name}>"),
            };
            format!("{}: {t}", f.name)
        })
        .collect();
    match &s.file_out {
        Some(f) => {
            let _ = writeln!(
                o,
                "struct Output {{ file: FileAnswer }}   // the answer is this file and nothing else; its type is one of: {}; a file the body builds has at most {} bytes",
                f.types.join(", "),
                f.max_bytes
            );
            let _ = writeln!(
                o,
                "FileAnswer::text(name: &str, content_type: &str, text: String) -> FileAnswer\nFileAnswer::bytes(name: &str, content_type: &str, bytes: Vec<u8>) -> FileAnswer\nFileAnswer::kept(id: i64) -> FileAnswer   // a kept file (cx.files.keep), sent from the store, never held in memory\nfile.header(name: &str, value: &str) -> FileAnswer   // attach dynamic `x-*` response header (e.g. .header(\"x-row-count\", &n.to_string()))"
            );
            if f.types.iter().any(|t| t == "text/csv") {
                let _ = writeln!(
                    o,
                    "FileAnswer::csv(name: &str, csv: Csv) -> FileAnswer   // text/csv\nCsv::new() -> Csv   // csv.row(cells: &[&str]): one line, quoted as CSV is, no cell a formula; csv.rows() -> usize; csv.text() -> &str"
                );
            }
        }
        None => {
            let _ = writeln!(o, "struct Output {}", fields(out));
        }
    }
    // The declared types: the body gets and builds them as plain structs.
    for t in &s.types {
        let _ = writeln!(o, "struct {} {}   // [types.{}]", t.name, fields(t.fields.iter().map(|f| format!("{}: {}", f.name, f.rust())).collect()), t.name);
    }
    let mut errs: Vec<String> = s
        .errors
        .iter()
        .map(|(n, st)| match s.error_payloads.get(n).copied().unwrap_or(crate::spec::ErrorPayload::Static) {
            crate::spec::ErrorPayload::Static => format!("{} /* {st} */", camel(n)),
            crate::spec::ErrorPayload::Detail => format!("{}(String) /* {st} */", camel(n)),
            crate::spec::ErrorPayload::Json => format!("{}(String) /* {st}, json */", camel(n)),
        })
        .collect();
    let mut built_in = vec!["Invalid(String)"];
    if has_unauthorized(s) {
        built_in.push("Unauthorized");
    }
    if has_forbidden_auto(s) {
        built_in.push("Forbidden");
    }
    if has_redirect_err(s) {
        built_in.push("Redirect(String)");
    }
    if errs.is_empty() {
        errs.push("/* none declared */".to_string());
    }
    let _ = writeln!(
        o,
        "enum Error {{ {} }}   // built in, for the framework and for the body to return: {}; `?` on a query converts a database failure",
        errs.join(", "),
        built_in.join(", ")
    );
    for q in &s.queries {
        if matches!(q.returns, Returns::One | Returns::OneOpt | Returns::Many) {
            let canon = canonical_row_query(s, q);
            if canon.name != q.name {
                if canon.rust_row() == q.rust_row() {
                    continue;
                }
                let _ = writeln!(o, "type {} = {};   // same columns as {}", q.rust_row(), canon.rust_row(), canon.name);
            } else {
                let _ = writeln!(o, "struct {} {}", q.rust_row(), fields(q.cols.iter().map(|c| format!("{}: {}", c.name, c.ty.rust(c.nullable))).collect()));
            }
        }
    }
    for q in &s.queries {
        let rn = q.rust_row();
        let ret = match &q.returns {
            Returns::One => rn,
            Returns::OneOpt => format!("Option<{rn}>"),
            Returns::Many => format!("Vec<{rn}>"),
            Returns::Exec => "i64".to_string(),
            Returns::Id => "i64".to_string(),
            Returns::Scalar(ty, opt) => ty.rust(*opt),
        };
        let args: Vec<String> = q.args.iter().map(|(n, ty, opt)| format!("{n}: {}", query_arg(q, n, *ty, *opt))).collect();
        let _ = writeln!(o, "cx.db.{}({}) -> Result<{ret}, DbError>", q.name, args.join(", "));
    }
    match (s.kind, &s.actor) {
        (Kind::Job, _) => {}
        (_, ActorRule::Public) => {
            o.push_str("cx.actor: Option<Actor>   // Actor { id: i64, role: String, sub: String, key_id: Option<String> }\n");
            if app.api_keys.is_some() || !app.jwt.is_empty() {
                o.push_str("cx.auth_refused: bool   // true when the request carried an invalid, expired, or revoked API key / JWT\n");
                o.push_str("cx.auth_refused_kind: Option<&'static str>   // Some(\"api_key\") or Some(\"jwt\") when auth_refused is true, else None\n");
            }
        }
        _ => o.push_str("cx.actor: Actor   // Actor { id: i64, role: String, sub: String, key_id: Option<String> }\n"),
    }
    if s.kind != Kind::Job {
        o.push_str("cx.retry_after(secs: i64)   // dynamic Retry-After seconds (1..=86400) on an error response\n");
    }
    if s.queries.iter().filter(|q| q.writes.is_empty() && !matches!(q.returns, Returns::Exec | Returns::Id)).count() >= 2
        && !s.queries.iter().any(|q| q.name == "pipeline" || q.name == "run")
    {
        o.push_str("cx.db.pipeline()   // queue independent read queries and run them in 1 RTT on PostgreSQL: let mut p = cx.db.pipeline(); let h = p.<q>(..); let r = p.run()?; let v = r.<q>(h)?;\n");
    }
    o.push_str("cx.now: i64   // Unix milliseconds, fixed for the call\ncx.rng: Rng   // .range(lo, hi) -> i64, .token() -> String\n");
    if s.live {
        o.push_str(if shared_live(app, s) {
            "// live: one render serves every watcher with the same role and input (neither body.rs nor the layout names the actor)\n"
        } else {
            "// live: rendered once per caller (body.rs or the layout names the actor, or a watch key is actor.id)\n"
        });
    }
    if s.mail {
        o.push_str("cx.mail.send(to: &str, subject: &str, text: &str)\ncx.mail.send_mail(Mail::new(to, subject, text).html(..).from(..).reply_to(..).list_unsubscribe(..).tag(k, v).idempotency_key(..))\n");
    }
    for j in &s.jobs {
        let args: Vec<String> =
            app.specs.iter().find(|x| &x.id == j).map(|t| t.input.iter().map(|f| format!(", {}: {}", f.name, f.rust_arg())).collect()).unwrap_or_default();
        let fname = j.replace('/', "_");
        o.push_str(&format!(
            "cx.jobs.{fname}(delay_ms: i64{})   // queues job {j} (also {fname}_once, {fname}_at, {fname}_once_at, cancel_{fname}(key: &str))\n",
            args.concat()
        ));
    }
    if s.session {
        o.push_str("cx.session.sign_in(id: i64, role: &str)\ncx.session.sign_in_sub(sub: &str, role: &str)\ncx.session.sign_out()\ncx.session.end_all(user_id: i64)\ncx.session.end_all_sub(sub: &str)\n");
    }
    if s.password {
        o.push_str(
            "cx.password.hash(password: &str) -> String   // the string to store, never the password\ncx.password.verify(password: &str, hash: &str) -> bool\ncx.password.verify_absent(password: &str) -> bool   // always false; costs what a verify costs: call it when there is no such user\ncx.password.outdated(hash: &str) -> bool   // made at a lower cost than today's: store hash(password) again after a verify\n",
        );
    }
    if s.files {
        o.push_str(
            "cx.files.keep(file: &UploadedFile) -> Result<i64, DbError>   // an id to store in a row; `?` passes a failure on\ncx.files.keep_text(name: &str, content_type: &str, text: String) -> Result<i64, DbError>   // a file this script made; also keep_bytes(name, content_type, bytes: Vec<u8>)\ncx.files.presign_upload(content_type: &str, max_bytes: i64, ttl_secs: i64) -> Result<PresignedUpload, DbError>   // direct signed PUT URL to R2/S3 (or /_kumi/upload in local dev)\ncx.files.confirm_upload(key: &str, name: &str, content_type: &str, max_bytes: i64) -> Result<i64, DbError>   // verifies uploaded object via HEAD and records a kept file id\ncx.files.forget(id: i64)\ncx.files.url(id: i64) -> String   // what {{ file_url(id) }} gives: signed, one to two hours; with KUMI_FILES=s3 a redirect to a presigned GET\ncx.files.public_url(id: i64) -> String   // a lasting address for what anyone may see; KUMI_FILES_PUBLIC_URL (a CDN) serves it where set\n",
        );
    }
    if s.sse_action {
        o.push_str(
            "cx.stream.event(event: &str, data: &str) -> bool   // emit SSE event immediately (false if client disconnected)\ncx.stream.json(event: &str, value: &Json) -> bool   // emit JSON SSE event\ncx.stream.data(data: &str) -> bool   // emit unnamed SSE data frame\ncx.stream.comment(text: &str) -> bool   // emit SSE heartbeat comment\ncx.stream.is_closed() -> bool\n",
        );
    }
    if !s.http.is_empty() {
        let hosts: Vec<&str> = s.http.iter().map(|h| h.host.as_str()).collect();
        for h in s.http.iter().filter(|h| !h.headers.is_empty()) {
            o.push_str(&format!(
                "cx.http.header(name: &str, value: &str)   // on the next request only, chained: cx.http.header(..).post_json(..); for {}: {}\n",
                h.host,
                h.headers.join(", ")
            ));
        }
        for h in s.http.iter().filter(|h| h.bearer) {
            o.push_str(&format!(
                "cx.http.bearer(token: &str)   // on the next request only, chained: cx.http.bearer(&token).get(..); sends authorization: Bearer <token> to {}\n",
                h.host
            ));
        }
        o.push_str("cx.http.key(key: &str)   // on the next request with a body, chained: the Idempotency-Key, made from what the request is about (an order's id), so that a caller's second try is the same request to the receiver\n");
        o.push_str(&format!(
            "cx.http.get(url: &str) -> HttpAnswer   // waited for; hosts: {}\ncx.http.post_json(url: &str, body: &str) -> HttpAnswer   // waited for\ncx.http.post_text(url: &str, content_type: &str, body: &str) -> HttpAnswer   // waited for (e.g. text/plain, application/x-ndjson, text/csv)\ncx.http.post_form(url: &str, fields: &[(&str, &str)]) -> HttpAnswer   // waited for\ncx.http.put_json(url: &str, body: &str) -> HttpAnswer   // waited for\ncx.http.put_text(url: &str, content_type: &str, body: &str) -> HttpAnswer   // waited for\ncx.http.patch_json(url: &str, body: &str) -> HttpAnswer   // waited for\ncx.http.delete(url: &str) -> HttpAnswer   // waited for\ncx.http.delete_json(url: &str, body: &str) -> HttpAnswer   // waited for\ncx.http.retries(n: i64)   // chained on the next waited request (0..=5): retries 408/409/429/5xx/network with backoff & Retry-After within the call deadline\ncx.http.post_json_later(url: &str, body: &str)   // stored with the transaction, sent after the commit, retried\ncx.http.get_file(url: &str, name: &str, types: &[&str], max_bytes: i64) -> Result<UploadedFile, String>   // waited for; the answer's body saved to a file, never whole in memory; Err (and nothing on the disk): no answer, not 2xx, over max_bytes, a type outside types (empty: any); keep it with cx.files.keep(&file)?\ncx.http.post_file(url: &str, file: &UploadedFile) -> HttpAnswer   // waited for; the file's bytes as the body, under its content type; also put_file(url, file); at most the host's max_bytes\nHttpAnswer {{ status: i64, body: String, final_url: String, ms: i64, error: String }}   // status 0: no answer came (error: private_address|invalid_url|timeout|dns|tls|connect|redirect|too_large|network); .ok() -> bool (200 to 299); .header(name) -> Option<&str>; .text(path) -> Option<String>, .int(path) -> Option<i64>, .flag(path)/.bool(path) -> Option<bool> read a JSON body (\"data.0.id\")\njson_text(s: &str) -> String   // s as a JSON string with its quotes, for building a body\n",
            hosts.join(", ")
        ));
    }
    if s.request_meta {
        if s.request_meta_ip {
            o.push_str("cx.meta: &RequestMeta   // RequestMeta { user_agent, referer, origin, ip_hash, client_ip, dnt, sec_gpc, accept_language }\n");
        } else {
            o.push_str("cx.meta: &RequestMeta   // RequestMeta { user_agent, referer, origin, ip_hash, dnt, sec_gpc, accept_language }\n");
        }
    }
    if !s.cookies.is_empty() {
        let names = s.cookies.join(", ");
        if s.kind == Kind::Action {
            o.push_str(&format!("cx.cookies.get(name: &str) -> Option<&str>, .set(name: &str, value: &str, max_age_secs: i64), .clear(name: &str)   // declared cookies: {names} (HttpOnly, SameSite=Lax, Secure in prod)\n"));
        } else {
            o.push_str(&format!("cx.cookies.get(name: &str) -> Option<&str>   // declared cookies (read-only on pages): {names}\n"));
        }
    }
    if s.crypto {
        o.push_str("cx.crypto.seal(&plaintext) -> String, .open(&ciphertext) -> Option<String>, .try_open(&ciphertext) -> Result<String, &'static str>   // authenticated encryption at rest (pass `&cx.crypto` to helpers taking `&Crypto`)\n");
    }
    if s.kind == Kind::Job {
        let max_att = s.job_retry.as_ref().map_or(kumi_rt::worker::MAX_ATTEMPTS, |r| r.max_attempts);
        o.push_str(&format!(
            "cx.job.attempt() -> i64   // 1-based attempt number (1..={max_att})\ncx.job.max_attempts() -> i64   // {max_att}\ncx.job.is_last_attempt() -> bool   // true on final retry\ncx.job.elapsed_ms() -> i64   // wall-clock ms since this attempt started (0 in tests)\n"
        ));
    }
    if !s.steps.is_empty() {
        o.push_str(&format!(
            "cx.steps.current() -> &'static str   // active step in [{}]\ncx.steps.advance(delay_ms: i64) -> bool   // schedule next step in same transaction (false on final step)\ncx.steps.goto(step: &str, delay_ms: i64)   // schedule a named step in same transaction\n",
            s.steps.join(", ")
        ));
    }
    if !s.secrets.is_empty() {
        o.push_str(&format!(
            "cx.secrets.equals(name: &str, value: &str) -> bool   // constant-time check against declared env secrets: {}\ncx.secrets.is_set(name: &str) -> bool   // true when the declared env secret is set and non-empty\ncx.secrets.hmac_sha256_hex(name: &str, text: &str) -> Option<String>   // HMAC-SHA-256 hex keyed by a declared secret without revealing it\ncx.secrets.hmac_sha256_base64(name: &str, text: &str) -> Option<String>   // HMAC-SHA-256 standard Base64 keyed by UTF-8 secret bytes\ncx.secrets.hmac_sha256_base64_key(name: &str, text: &str) -> Option<String>   // HMAC-SHA-256 standard Base64 keyed by Base64-decoded secret bytes (e.g. Azure Blob SAS)\ncx.secrets.sign_rs256_jwt(name: &str, claims_json: &str) -> Result<String, String>   // sign RS256 JWT with raw/Base64 PEM RSA private key or service-account JSON (also .sign_rs256_jwt_with_kid)\n",
            s.secrets.join(", ")
        ));
    }
    if !s.env_vars.is_empty() {
        o.push_str(&format!("cx.env.get(name: &str) -> Option<&str>   // read declared non-secret config env vars: {}\n", s.env_vars.join(", ")));
    }
    if s.flags.is_some() {
        o.push_str("cx.flags.on(name: &str) -> bool   // a feature flag, for everyone; .on_for_user(name, user_id), .on_for_team(name, team_id): their own row when there is one. A flag nobody made is off\n");
    }
    if let Some(hook) = &s.webhook {
        if hook.scheme == crate::spec::WebhookScheme::None {
            o.push_str("cx.payload.text(path: &str) -> Option<String>   // the request's JSON body by path (\"data.object.customer\"); also .int(path) -> Option<i64>, .flag(path) -> Option<bool>, .json(path) -> Option<Json>, .raw() -> &str, .sha256() -> &str\n// unsigned webhook (scheme = \"none\"): authenticate inside the script (e.g. a secret path token or payload check)\n");
        } else if hook.scheme == crate::spec::WebhookScheme::Token {
            o.push_str(&format!(
                "cx.payload.text(path: &str) -> Option<String>   // the request's JSON body by path (\"data.object.customer\"); also .int(path) -> Option<i64>, .flag(path) -> Option<bool>, .json(path) -> Option<Json>, .raw() -> &str, .sha256() -> &str\n// every request is checked before this script runs: the {} header must match {} in constant time; a request that fails is answered 401\n",
                hook.header, hook.secret
            ));
        } else {
            o.push_str(&format!(
                "cx.payload.text(path: &str) -> Option<String>   // the request's JSON body by path (\"data.object.customer\"); also .int(path) -> Option<i64>, .flag(path) -> Option<bool>, .json(path) -> Option<Json>, .raw() -> &str, .sha256() -> &str\n// every request is checked before this script runs: {} of the raw body under {}; a request that fails is answered 401\n",
                match hook.scheme {
                    crate::spec::WebhookScheme::Stripe if hook.header == kumi_rt::webhook::STRIPE_HEADER => "the Stripe-Signature header".to_string(),
                    crate::spec::WebhookScheme::Stripe if hook.prefix == kumi_rt::webhook::TIKTOK_PREFIX && hook.header == kumi_rt::webhook::TIKTOK_HEADER => {
                        "the TikTok-Signature header".to_string()
                    }
                    crate::spec::WebhookScheme::Stripe => format!("the `{}` HMAC header", hook.header),
                    crate::spec::WebhookScheme::Svix => "the Svix-Signature headers".to_string(),
                    crate::spec::WebhookScheme::Hmac => "an HMAC-SHA-256 signature".to_string(),
                    crate::spec::WebhookScheme::Token | crate::spec::WebhookScheme::None => "no signature".to_string(),
                },
                hook.secret
            ));
        }
    }
    o.push_str("pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error>\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn hoisted_test_consts_emit_once_per_test_crate_and_never_in_non_test_builds() {
        let dir = std::env::temp_dir().join(format!("kumi-hoisted-consts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("kumi.toml"),
            "name = \"hoist\"\n\n[[invariant]]\nname = \"non_negative\"\nsql = \"SELECT COUNT(*) FROM notes WHERE id < 0\"\nis = 0\n",
        )
        .unwrap();
        std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n").unwrap();
        std::fs::write(dir.join("seed.sql"), "INSERT INTO notes (id, body) VALUES (1, 'seed-one');\n").unwrap();
        for (name, extra_inv) in
            [("one", ""), ("two", ""), ("three", "\n[[invariant]]\nname = \"local_inv\"\nsql = \"SELECT COUNT(*) FROM notes WHERE body = ''\"\nis = 0\n")]
        {
            let sc = dir.join(format!("scripts/notes/{name}"));
            std::fs::create_dir_all(&sc).unwrap();
            std::fs::write(
                sc.join("spec.toml"),
                format!(
                    "kind = \"action\"\nroute = \"POST /notes/{name}\"\nactor = \"public\"\n[input]\nbody = {{ type = \"text\", max = 40 }}\n[output]\nid = \"int\"\n[effects]\nwrite = [\"notes\"]\n[query.add]\nsql = \"INSERT INTO notes (body) VALUES (:body)\"\nargs = {{ body = \"text\" }}\nreturns = \"id\"\n[[example]]\nname = \"adds\"\ninput = {{ body = \"hi\" }}\nok = {{ id = 1 }}\n{extra_inv}"
                ),
            )
            .unwrap();
            std::fs::write(
                sc.join("body.rs"),
                "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { id: cx.db.add(&input.body)? }) }\n",
            )
            .unwrap();
        }
        let mut d = Diags::default();
        let mut app = crate::spec::load(&dir, &mut d).unwrap();
        assert!(d.ok(), "{:?}", d.list);
        crate::sql::check(&mut app, &BTreeSet::new(), &mut d);
        assert!(d.ok(), "{:?}", d.list);

        // Whole-shard test code emits SCHEMA / APP_SEED once at crate root (not 3x).
        let shard_test = shard_code_for(&app, "notes", true, true, &mut d);
        assert!(d.ok(), "{:?}", d.list);
        assert_eq!(shard_test.matches("const SCHEMA: &str =").count(), 1);
        assert_eq!(shard_test.matches("const APP_SEED: &str =").count(), 1);
        // Crate root holds app-wide INVARIANTS once; only `three` (with a script-local invariant)
        // emits a second `const INVARIANTS:`, while `one` and `two` import it.
        assert_eq!(shard_test.matches("const INVARIANTS: &[(&str, &str, i64)] =").count(), 2);
        assert_eq!(shard_test.matches("use crate::__kumi_test_consts::INVARIANTS;").count(), 2);
        assert!(shard_test.contains("pub(crate) mod __kumi_test_consts"));

        // `test_part` also emits SCHEMA / APP_SEED once per part crate.
        let shard_specs: Vec<&Spec> = app.specs.iter().collect();
        let mut runner = String::new();
        let part = test_part(&app, "notes", &shard_specs, "shard_notes_part_0", &mut runner, &mut d);
        assert_eq!(part.matches("const SCHEMA: &str =").count(), 1);
        assert_eq!(part.matches("const APP_SEED: &str =").count(), 1);

        // Standalone single-script test crate emits SCHEMA / APP_SEED once, and body-only omits them.
        let body_only = script_root_body_for(&app, &app.specs[0], true, true, &mut d);
        assert!(!body_only.contains("const SCHEMA: &str ="));
        assert!(!body_only.contains("__kumi_test_consts {"));
        let full_script = script_root_for(&app, &app.specs[0], true, true, &mut d);
        assert_eq!(full_script.matches("const SCHEMA: &str =").count(), 1);
        assert_eq!(full_script.matches("const APP_SEED: &str =").count(), 1);

        // Non-test builds (Build / Check / whole_app_rs) NEVER emit test constants.
        let shard_rel = shard_code_for(&app, "notes", false, false, &mut d);
        let script_chk = script_root_for(&app, &app.specs[0], false, true, &mut d);
        let main_code = main_rs(&app);
        let whole = whole_app_rs(&app, &["notes".to_string()], &[("notes".to_string(), strip_shard_header(&shard_rel).to_string())], &main_code);
        for (label, src) in [("shard_rel", &shard_rel), ("script_chk", &script_chk), ("whole_app_rs", &whole)] {
            assert!(!src.contains("__kumi_test_consts"), "{label} leaked __kumi_test_consts");
            assert!(!src.contains("const SCHEMA"), "{label} leaked SCHEMA");
            assert!(!src.contains("const APP_SEED"), "{label} leaked APP_SEED");
            assert!(!src.contains("const INVARIANTS"), "{label} leaked INVARIANTS");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
