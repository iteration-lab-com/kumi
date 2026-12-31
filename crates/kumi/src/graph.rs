//! `kumi graph` and `kumi impact`: what in an app depends on what, and what a change reaches.
//!
//! Nothing here is guessed from names. The tables a script reads and writes are what the
//! database's own parser said when the SQL was checked, the helpers, partials, layouts and
//! types are what the code generator links a script with, and routes, roles, jobs and watched
//! tables are what the loaded specs hold. A script whose checks failed is still shown, and the
//! share that is proven (`verified_pct`) goes down with it.
//!
//! `affected.rs` asks the same relations the other way round: these files changed, which
//! tests can now come out differently.
use crate::affected;
use crate::diag::{Diags, Severity};
use crate::spec::{self, ActorRule, App, Database, Field, Kind, OutTy, Query, Returns, Spec, Ty, WatchKey};
use crate::tmpl;
use kumi_rt::json;
use rusqlite::Connection;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub type Names = BTreeSet<String>;

/// The most bytes `kumi impact` prints as text: an agent reads it before every change.
const FITS: usize = 2_000;
/// How many lines a section of `kumi graph` has before the rest is counted instead.
const ROWS: usize = 30;

/// Every kind of node, in the order the graph lists them.
const KINDS: &[&str] = &["table", "script", "live", "job", "invariant", "helper", "partial", "layout", "type", "role", "http_host", "auth", "queries"];

// ---------------------------------------------------------------------------------------
// What the files of an app say about each other
// ---------------------------------------------------------------------------------------

/// The helpers, partials and shared types one file uses itself (not through another).
#[derive(Default, Debug)]
pub struct Uses {
    pub helpers: Names,
    pub partials: Names,
    pub types: Names,
}

/// Who uses which helper, partial and type.
pub struct Links {
    /// By script id.
    pub scripts: BTreeMap<String, Uses>,
    pub helpers: BTreeMap<String, Uses>,
    /// Partials and the partials they include.
    pub partials: BTreeMap<String, Names>,
    /// Layouts and the partials they include.
    pub layouts: BTreeMap<String, Names>,
    /// Shared types and the shared types their fields are of.
    pub types: BTreeMap<String, Names>,
    /// `helpers/<name>_test.rs` by that name, with the helpers it names itself.
    pub helper_tests: BTreeMap<String, Names>,
    /// The partials `layouts/error.html` includes: they are in every script's answers.
    pub error_page: Names,
}

/// The partials a template includes, in any branch.
fn includes(src: &str) -> Names {
    fn walk(nodes: &[tmpl::Node], out: &mut Names) {
        for n in nodes {
            match n {
                tmpl::Node::Include { file, .. } => {
                    out.insert(file.clone());
                }
                tmpl::Node::For { body, .. } => walk(body, out),
                tmpl::Node::If { then, els, .. } => {
                    walk(then, out);
                    walk(els, out);
                }
                tmpl::Node::Text(_) | tmpl::Node::Expr { .. } => {}
            }
        }
    }
    let mut out = Names::new();
    if src.contains("include")
        && let Ok(nodes) = tmpl::parse(src)
    {
        walk(&nodes, &mut out);
    }
    out
}

/// Shared type names referenced in Rust source (without its comments and strings).
fn rust_shared_types(src: &str, shared: &Names) -> Names {
    if shared.is_empty() {
        return Names::new();
    }
    let code = spec::strip_rust_comments_and_strings(src);
    let mut out = Names::new();
    for w in code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if !w.is_empty() && shared.contains(w) {
            out.insert(w.to_string());
        }
    }
    out
}

fn type_names(fields: &[Field]) -> impl Iterator<Item = &String> {
    fields.iter().filter_map(|f| f.obj.as_ref())
}

/// The types a script's own input and output are of.
fn direct_types(s: &Spec) -> Names {
    let mut out: Names = type_names(&s.input).cloned().collect();
    for f in &s.output {
        if let OutTy::Obj(t, _) | OutTy::Objs(t) = &f.ty {
            out.insert(t.clone());
        }
    }
    out
}

impl Links {
    /// `gone`: helpers that are no longer there, by name. Whoever still names one uses it: that
    /// is the script the removal breaks.
    pub fn of(app: &App, gone: &Names) -> Links {
        let owned_known;
        let known: &[(String, String)] = if gone.is_empty() {
            &app.helpers
        } else {
            let mut k = app.helpers.clone();
            k.extend(gone.iter().filter(|g| !app.helpers.iter().any(|(name, _)| name == *g)).map(|g| (g.clone(), String::new())));
            owned_known = k;
            &owned_known
        };
        let shared: Names = app.shared_types.iter().map(|t| t.name.clone()).collect();
        let typed = |src: &str| -> Names { rust_shared_types(src, &shared) };
        let refs = |src: &str, inside: bool| -> Names {
            let mut found = Vec::new();
            if !known.is_empty() {
                crate::codegen::scan_helper_refs(src, known, inside, &mut found);
            }
            found.into_iter().collect()
        };
        let mut l = Links {
            scripts: BTreeMap::new(),
            helpers: BTreeMap::new(),
            partials: BTreeMap::new(),
            layouts: BTreeMap::new(),
            types: BTreeMap::new(),
            helper_tests: BTreeMap::new(),
            error_page: app.error_partials.clone(),
        };
        for (stem, src, _) in &app.helper_tests {
            l.helper_tests.insert(stem.strip_suffix("_test").unwrap_or(stem).to_string(), refs(src, false));
        }
        for (stem, src) in &app.helpers {
            let mut helpers = refs(src, true);
            helpers.remove(stem);
            l.helpers.insert(stem.clone(), Uses { helpers, partials: Names::new(), types: typed(src) });
        }
        for (file, src) in &app.partials {
            l.partials.insert(file.clone(), includes(src));
        }
        for (name, src) in &app.layouts {
            l.layouts.insert(name.clone(), includes(src));
        }
        for t in &app.shared_types {
            l.types.insert(t.name.clone(), type_names(&t.fields).filter(|n| shared.contains(*n)).cloned().collect());
        }
        for s in &app.specs {
            let mut types = typed(&s.body);
            types.extend(direct_types(s).intersection(&shared).cloned());
            for t in s.types.iter().filter(|t| !t.shared) {
                types.extend(type_names(&t.fields).filter(|n| shared.contains(*n)).cloned());
            }
            let mut partials = Names::new();
            for src in s.view.iter().chain(&s.head) {
                partials.extend(includes(src));
            }
            l.scripts.insert(s.id.clone(), Uses { helpers: refs(&s.body, false), partials, types });
        }
        l
    }

    fn helper_deps(&self) -> BTreeMap<String, Names> {
        self.helpers.iter().map(|(k, u)| (k.clone(), u.helpers.clone())).collect()
    }

    /// The helpers that are one of `names`, or use one of them through any number of others.
    pub fn helpers_reaching(&self, names: &Names) -> Names {
        reaching(&self.helper_deps(), names)
    }

    pub fn partials_reaching(&self, names: &Names) -> Names {
        reaching(&self.partials, names)
    }

    pub fn types_reaching(&self, names: &Names) -> Names {
        reaching(&self.types, names)
    }
}

/// `names`, and every key of `deps` that leads to one of them.
fn reaching(deps: &BTreeMap<String, Names>, names: &Names) -> Names {
    let mut out = names.clone();
    loop {
        let more: Vec<&String> = deps.iter().filter(|(k, to)| !out.contains(*k) && !to.is_disjoint(&out)).map(|(k, _)| k).collect();
        if more.is_empty() {
            return out;
        }
        out.extend(more.into_iter().cloned());
    }
}

// ---------------------------------------------------------------------------------------
// The database's own answers
// ---------------------------------------------------------------------------------------

struct Column {
    name: String,
    /// The type as the schema writes it; empty for PostgreSQL, whose check keeps names only.
    ty: String,
    notnull: bool,
    pk: bool,
}

struct Table {
    view: bool,
    columns: Vec<Column>,
}

/// Where SQLite's authorizer records accesses during `prepare`.
enum TouchSink {
    /// Collect table names touched (for `reads_of`).
    Tables(Names),
    /// Check accesses to one `(table, column)` with zero heap allocations per callback.
    Column { table: String, column: String, reads: bool, updates: bool, row_write: bool },
}

/// The tables of the schema, and what a statement touches in them.
struct Catalog {
    tables: BTreeMap<String, Table>,
    /// SQLite only.
    db: Option<(Connection, Arc<Mutex<TouchSink>>)>,
    /// PostgreSQL only: what each invariant and key query reads.
    reads: HashMap<String, Names>,
    has_views: bool,
    has_triggers: bool,
}

impl Catalog {
    fn open_sqlite(schema: &str, needs_sys: bool) -> Result<Catalog, String> {
        let mut conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        // SQLite in-memory connections start with foreign_keys=OFF: FK lookups are not script reads.
        if needs_sys {
            conn.execute_batch(&kumi_rt::sysschema::system_schema(kumi_rt::db::Dialect::Sqlite)).map_err(|e| e.to_string())?;
        }
        conn.execute_batch(schema).map_err(|e| crate::sql::batch_error(&e))?;
        let mut tables = BTreeMap::new();
        let mut has_views = false;
        {
            let sql = "SELECT l.name, l.type = 'view', c.name, c.type, c.\"notnull\", c.pk FROM pragma_table_list l JOIN pragma_table_info(l.name) c WHERE l.schema = 'main' AND l.type != 'shadow' AND l.name NOT LIKE 'sqlite_%' ORDER BY l.name, c.cid";
            let mut st = conn.prepare(sql).map_err(|e| e.to_string())?;
            let mut rows = st.query([]).map_err(|e| e.to_string())?;
            while let Some(r) = rows.next().map_err(|e| e.to_string())? {
                let read = |r: &rusqlite::Row| -> rusqlite::Result<(String, bool, Column)> {
                    Ok((r.get(0)?, r.get(1)?, Column { name: r.get(2)?, ty: r.get(3)?, notnull: r.get(4)?, pk: r.get::<_, i64>(5)? != 0 }))
                };
                let (table, view, column) = read(r).map_err(|e| e.to_string())?;
                has_views |= view;
                tables.entry(table).or_insert_with(|| Table { view, columns: Vec::new() }).columns.push(column);
            }
        }
        let has_triggers = contains_ascii_ci(schema, b"trigger");
        let sink: Arc<Mutex<TouchSink>> = Arc::new(Mutex::new(TouchSink::Tables(Names::new())));
        let log = sink.clone();
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            let mut guard = log.lock().unwrap_or_else(|e| e.into_inner());
            match &mut *guard {
                TouchSink::Tables(set) => {
                    let table_name = match ctx.action {
                        AuthAction::Read { table_name, .. }
                        | AuthAction::Update { table_name, .. }
                        | AuthAction::Insert { table_name }
                        | AuthAction::Delete { table_name } => table_name,
                        _ => return Authorization::Allow,
                    };
                    if !table_name.starts_with("sqlite_") && !set.contains(table_name) {
                        set.insert(table_name.to_string());
                    }
                }
                TouchSink::Column { table, column, reads, updates, row_write } => match ctx.action {
                    AuthAction::Read { table_name, column_name } if table_name.eq_ignore_ascii_case(table) && column_name.eq_ignore_ascii_case(column) => {
                        *reads = true;
                    }
                    AuthAction::Update { table_name, column_name } if table_name.eq_ignore_ascii_case(table) && column_name.eq_ignore_ascii_case(column) => {
                        *updates = true;
                    }
                    AuthAction::Insert { table_name } | AuthAction::Delete { table_name } if table_name.eq_ignore_ascii_case(table) => {
                        *row_write = true;
                    }
                    _ => {}
                },
            }
            Authorization::Allow
        }))
        .map_err(|e| e.to_string())?;
        Ok(Catalog { tables, db: Some((conn, sink)), reads: HashMap::new(), has_views, has_triggers })
    }

    fn open(app: &App) -> Result<Catalog, String> {
        if app.database == Database::Postgres {
            let selects = other_selects(app);
            let (tables, reads) = crate::pg::facts(app, &selects.iter().map(String::as_str).collect::<Vec<_>>());
            let column = |name: &String| Column { name: name.clone(), ty: String::new(), notnull: false, pk: false };
            let tables = tables.iter().map(|(t, cols)| (t.clone(), Table { view: false, columns: cols.iter().map(column).collect() })).collect();
            let reads = selects.into_iter().zip(reads).filter_map(|(sql, r)| Some((sql, r?))).collect();
            return Ok(Catalog { tables, db: None, reads, has_views: true, has_triggers: true });
        }
        Self::open_sqlite(&app.schema, names_system_table(app))
    }

    /// Check whether `sql` reads, updates, or row-writes `(table, column)`, or `None` when the
    /// database cannot say (PostgreSQL or unpreparable SQL).
    fn column_touches(&self, sql: &str, table: &str, column: &str) -> Option<(bool, bool, bool)> {
        let (conn, sink) = self.db.as_ref()?;
        {
            let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
            match &mut *guard {
                TouchSink::Column { table: t, column: c, reads, updates, row_write } if t == table && c == column => {
                    *reads = false;
                    *updates = false;
                    *row_write = false;
                }
                slot => {
                    *slot = TouchSink::Column { table: table.to_string(), column: column.to_string(), reads: false, updates: false, row_write: false };
                }
            }
        }
        conn.prepare(sql).ok()?;
        let guard = sink.lock().unwrap_or_else(|e| e.into_inner());
        match &*guard {
            TouchSink::Column { reads, updates, row_write, .. } => Some((*reads, *updates, *row_write)),
            TouchSink::Tables(_) => None,
        }
    }

    /// The tables a SELECT reads.
    fn reads_of(&self, sql: &str) -> Option<Names> {
        let Some((conn, sink)) = self.db.as_ref() else {
            return self.reads.get(sql).cloned();
        };
        {
            let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
            match &mut *guard {
                TouchSink::Tables(set) => set.clear(),
                slot => *slot = TouchSink::Tables(Names::new()),
            }
        }
        conn.prepare(sql).ok()?;
        let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
        match &mut *guard {
            TouchSink::Tables(set) => Some(std::mem::take(set).into_iter().filter(|t| self.tables.contains_key(t)).collect()),
            TouchSink::Column { .. } => None,
        }
    }

    /// Whether a query of the app reads and sets one column. Where the database does not say
    /// (PostgreSQL), a statement that reads the table and names the column or takes them all
    /// (`*`) reads it, and one that writes the table and assigns the column sets it.
    fn column_use(&self, q: &Query, table: &str, column: &str, column_lower: &str) -> (bool, bool) {
        let writes_table = q.writes.contains(table);
        if !q.reads.contains(table) && !writes_table {
            return (false, false);
        }
        // Without views or triggers, a read-only query that neither mentions the column nor
        // expands `*` cannot read or write that column.
        if !writes_table && !self.has_views && !self.has_triggers && !contains_ascii_ci(&q.sql, column_lower.as_bytes()) && !q.sql.contains('*') {
            return (false, false);
        }
        let Some((reads, sets, row_write)) = self.column_touches(&q.positional, table, column) else {
            let named = names_column(&q.sql, column_lower);
            let inserts = inserted_columns(&q.sql, table);
            let put = inserts.is_some_and(|list| list.is_none_or(|l| l.contains(column_lower)));
            return (q.reads.contains(table) && named, q.writes.contains(table) && (put || assigned_columns(&q.sql).contains(column_lower)));
        };
        let puts = if !row_write {
            false
        } else {
            match inserted_columns(&q.sql, table) {
                // `INSERT INTO t VALUES (...)`: every column, in order.
                Some(None) => true,
                Some(Some(list)) => list.contains(column_lower),
                // A trigger that puts rows into the table: which columns, only its text says.
                None => !sql_has_word(&q.sql, "delete"),
            }
        };
        (reads, sets || puts)
    }
}

/// Whether a statement names a column, or takes every column.
fn names_column(sql: &str, column_lower: &str) -> bool {
    sql_has_word(sql, column_lower) || sql.replace(' ', "").replace("(*)", "").contains('*')
}

/// The columns an `INSERT INTO <table> (...)` names, lower-case: `None` when the statement puts
/// nothing into the table itself, `Some(None)` when it gives no list.
fn inserted_columns(sql: &str, table: &str) -> Option<Option<Names>> {
    let lower = sql.to_ascii_lowercase();
    let table = table.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("into") {
        let rest = lower[from + at + 4..].trim_start();
        from += at + 4;
        let name: String = rest.chars().take_while(|c| !c.is_whitespace() && *c != '(').collect();
        if name.trim_matches(['"', '`', '[', ']']).rsplit('.').next() != Some(table.as_str()) {
            continue;
        }
        let after = rest[name.len()..].trim_start();
        let after = after.strip_prefix("as ").map_or(after, |a| a.trim_start().trim_start_matches(|c: char| c.is_alphanumeric() || c == '_').trim_start());
        return Some(after.strip_prefix('(').and_then(|a| a.split_once(')')).map(|(list, _)| words(list)));
    }
    None
}

/// The columns the `SET` of a statement assigns, lower-case: `SET a = 1, (b, c) = (2, 3)`.
fn assigned_columns(sql: &str) -> Names {
    let parts = affected::pieces(sql);
    let mut out = Names::new();
    for start in parts.iter().enumerate().filter(|(_, p)| *p == "set").map(|(i, _)| i + 1) {
        let (mut depth, mut name, mut list) = (0, true, false);
        for (i, p) in parts.iter().enumerate().skip(start) {
            match p.as_str() {
                "(" if name => (name, list) = (false, true),
                ")" if list => list = false,
                "," if list => {}
                _ if list => {
                    out.insert(p.clone());
                }
                "(" => depth += 1,
                ")" if depth == 0 => break,
                ")" => depth -= 1,
                "," if depth == 0 => name = true,
                "from" if depth == 0 && parts[i - 1] == "distinct" => {}
                "where" | "from" | "returning" | ";" if depth == 0 => break,
                _ if name => {
                    out.insert(p.clone());
                    name = false;
                }
                _ => {}
            }
        }
    }
    out
}

/// ASCII case-insensitive substring check without allocating. `needle_lower` must be ASCII lowercase.
pub fn contains_ascii_ci(haystack: &str, needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    haystack.as_bytes().windows(needle_lower.len()).any(|w| w.iter().zip(needle_lower).all(|(&a, &b)| a.to_ascii_lowercase() == b))
}

/// Visit every SQL word (outside `'...'` strings and `--`/`/*` comments) without allocating.
fn visit_sql_words(sql: &str, mut f: impl FnMut(&str) -> bool) -> bool {
    let b = sql.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let past = |from: usize, end: &[u8]| (from..b.len()).find(|&k| b[k..].starts_with(end)).map_or(b.len(), |k| k + end.len());
        match b[i] {
            b'\'' => {
                let esc = i > 0 && matches!(b[i - 1], b'e' | b'E') && (i == 1 || !(b[i - 2].is_ascii_alphanumeric() || b[i - 2] == b'_' || b[i - 2] == b'$'));
                i += 1;
                while i < b.len() {
                    if esc && b[i] == b'\\' {
                        let step = sql[i + 1..].chars().next().map_or(0, char::len_utf8);
                        i += 1 + step;
                        continue;
                    }
                    if b[i] == b'\'' {
                        if b.get(i + 1) == Some(&b'\'') {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'-' if b.get(i + 1) == Some(&b'-') => i = past(i + 2, b"\n"),
            b'/' if b.get(i + 1) == Some(&b'*') => i = past(i + 2, b"*/"),
            c if c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80 => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] >= 0x80) {
                    i += 1;
                }
                if f(&sql[start..i]) {
                    return true;
                }
            }
            _ => i += 1,
        }
    }
    false
}

/// True when `sql` contains `needle_lower` (already lowercase) as a SQL word outside strings/comments.
pub fn sql_has_word(sql: &str, needle_lower: &str) -> bool {
    visit_sql_words(sql, |w| w.eq_ignore_ascii_case(needle_lower))
}

/// True when `sql` contains any word in `targets` (all lowercase) outside strings/comments.
pub fn sql_has_any_word(sql: &str, targets: &Names) -> bool {
    if targets.is_empty() {
        return false;
    }
    let mut buf = [0u8; 64];
    visit_sql_words(sql, |w| {
        if w.len() <= buf.len() && w.is_ascii() {
            for (dst, &src) in buf.iter_mut().zip(w.as_bytes()) {
                *dst = src.to_ascii_lowercase();
            }
            let lower = std::str::from_utf8(&buf[..w.len()]).unwrap_or("");
            targets.contains(lower)
        } else {
            targets.contains(&w.to_ascii_lowercase())
        }
    })
}

/// The words of a SQL text, lower-case: names (also quoted ones) and keywords, without the
/// texts and comments in it.
pub fn words(sql: &str) -> Names {
    let mut out = Names::new();
    visit_sql_words(sql, |w| {
        out.insert(w.to_ascii_lowercase());
        false
    });
    out
}

/// The statements outside the scripts' own queries: invariants, `[api_keys]` and `[jwt]`.
fn other_selects(app: &App) -> Vec<String> {
    let mut out: Vec<String> = app.invariants.iter().chain(app.specs.iter().flat_map(|s| &s.invariants)).map(|i| i.sql.clone()).collect();
    out.extend(auth_queries(app).into_iter().map(|(_, sql)| sql));
    out
}

/// Whether the app's SQL can touch one of kumi's own tables. Making them takes longer than all
/// the rest of a small app's graph, and hardly an app names one.
fn names_system_table(app: &App) -> bool {
    let named = |text: &str| contains_ascii_ci(text, b"kumi_");
    let of_script = |s: &Spec| {
        s.queries.iter().any(|q| named(&q.sql))
            || s.flags.iter().chain(s.watch.iter().map(|w| &w.table)).any(|t| named(t))
            || s.invariants.iter().any(|i| named(&i.sql))
    };
    named(&app.schema)
        || app.invariants.iter().any(|i| named(&i.sql))
        || app.specs.iter().any(of_script)
        || app.api_keys.as_ref().is_some_and(|(q, u, _)| named(q) || u.as_deref().is_some_and(named))
        || app.jwt.iter().any(|j| j.query.as_deref().is_some_and(named))
}

/// The queries that say who a caller is, as the server runs them, by the name of their node.
fn auth_queries(app: &App) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some((query, used, _)) = &app.api_keys {
        out.push(("api_keys".to_string(), spec::key_sql(query)));
        out.extend(used.iter().map(|u| ("api_keys".to_string(), spec::key_sql(u))));
    }
    for (i, j) in app.jwt.iter().enumerate() {
        let name = if i == 0 { "jwt".to_string() } else { format!("jwt_{}", i + 1) };
        out.extend(j.query.iter().map(|q| (name.clone(), spec::jwt_sql(q))));
    }
    out
}

/// An invariant of the app as a query, for the PostgreSQL check to describe.
pub fn as_query(sql: &str) -> Query {
    Query {
        name: "select".into(),
        sql: sql.to_string(),
        args: Vec::new(),
        lists: Names::new(),
        returns: Returns::Scalar(Ty::Int, true),
        row_type: None,
        cols_override: BTreeMap::new(),
        allow_scan: true,
        custom_plan: false,
        shared_source: None,
        positional: String::new(),
        order: Vec::new(),
        cols: Vec::new(),
        reads: Names::new(),
        writes: Names::new(),
    }
}

// ---------------------------------------------------------------------------------------
// The graph
// ---------------------------------------------------------------------------------------

/// A value of a node, as JSON has it.
enum Val {
    Text(String),
    List(Vec<String>),
    Yes,
    Columns(Vec<(String, String, bool, bool)>),
}

struct Node {
    id: String,
    kind: &'static str,
    label: String,
    attrs: Vec<(&'static str, Val)>,
}

struct Edge {
    from: String,
    to: String,
    kind: &'static str,
    /// The queries the edge comes from, or the column it goes through.
    via: Vec<String>,
}

pub struct Graph {
    app: String,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    /// Edges to something the app does not have, as `from kind to`.
    unresolved: Vec<String>,
    /// Scripts (`shard/name`) whose checks found a problem: what they reach may be incomplete.
    unverified: Vec<String>,
}

/// The kind of a script's node: a job, a page that is pushed when its tables change, or the rest.
fn kind_of(s: &Spec) -> &'static str {
    match s.kind {
        Kind::Job => "job",
        Kind::Page if s.live => "live",
        _ => "script",
    }
}

fn node_of(s: &Spec) -> String {
    format!("{}:{}", kind_of(s), s.id)
}

/// A name for a sentence: `an invoice has lines` is `an_invoice_has_lines`.
fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    out.trim_end_matches('_').to_string()
}

fn partial_name(file: &str) -> &str {
    file.strip_suffix(".html").unwrap_or(file)
}

fn route(s: &Spec) -> String {
    match s.kind {
        Kind::Job => s.schedule.as_ref().map_or("a queued job".to_string(), |x| format!("a job, {x}")),
        _ => format!("{} {}", s.method, crate::codegen::route_path_str(s)),
    }
}

fn files_of(s: &Spec) -> Vec<String> {
    let folder = format!("scripts/{}", s.id);
    let mut out = vec![format!("{folder}/spec.toml"), format!("{folder}/body.rs")];
    for (file, _) in s.queries.iter().filter_map(|q| q.shared_source.as_ref()) {
        if !out.contains(file) {
            out.push(file.clone());
        }
    }
    out.extend(s.view.as_ref().map(|_| format!("{folder}/view.html")));
    out.extend(s.head.as_ref().map(|_| format!("{folder}/head.html")));
    out.extend(s.island.as_ref().and_then(|p| Some(format!("{folder}/{}", p.file_name()?.to_str()?))));
    out
}

/// Where the schema is written.
pub fn schema_file(app: &App) -> &str {
    app.written.get("schema").and_then(|v| v.as_str()).unwrap_or("schema.sql")
}

/// Functions that give rows and no table of anyone's.
const ROW_FUNCTIONS: &[&str] = &["json_each", "json_tree", "generate_series"];

struct Builder {
    nodes: BTreeMap<String, Node>,
    edges: BTreeMap<(String, &'static str, String), Vec<String>>,
}

impl Builder {
    fn node(&mut self, kind: &'static str, name: &str, label: &str, attrs: Vec<(&'static str, Val)>) -> String {
        let id = format!("{kind}:{name}");
        self.nodes.entry(id.clone()).or_insert_with(|| Node { id: id.clone(), kind, label: label.to_string(), attrs });
        id
    }

    fn edge(&mut self, from: &str, kind: &'static str, to: String, via: Option<&str>) {
        let list = self.edges.entry((from.to_string(), kind, to)).or_default();
        if let Some(v) = via
            && !list.iter().any(|x| x == v)
        {
            list.push(v.to_string());
        }
    }
}

impl Graph {
    fn of(app: &App, links: &Links, catalog: &Catalog, unverified: Vec<String>) -> Graph {
        let mut b = Builder { nodes: BTreeMap::new(), edges: BTreeMap::new() };
        for s in &app.specs {
            let mut attrs = vec![("shard", Val::Text(s.shard.clone()))];
            match s.kind {
                Kind::Job => attrs.extend(s.schedule.iter().map(|x| ("schedule", Val::Text(x.clone())))),
                _ => {
                    attrs.push(("method", Val::Text(s.method.clone())));
                    attrs.push(("route", Val::Text(crate::codegen::route_path_str(s))));
                }
            }
            let what = match s.kind {
                Kind::Action => "action",
                Kind::Page => "page",
                Kind::Job => "job",
            };
            attrs.push(("script_kind", Val::Text(what.into())));
            if s.kind != Kind::Job {
                attrs.push(("actor", Val::Text(s.actor.shown())));
            }
            if !s.doc.is_empty() {
                attrs.push(("doc", Val::Text(s.doc.clone())));
            }
            attrs.push(("files", Val::List(files_of(s))));
            let me = b.node(kind_of(s), &s.id, &s.id, attrs);
            for q in &s.queries {
                if let Some((file, name)) = &q.shared_source {
                    let source = b.node("queries", file, file, vec![("file", Val::Text(file.clone()))]);
                    b.edge(&me, "uses_query", source, Some(name));
                }
                for t in q.reads.iter().filter(|t| !ROW_FUNCTIONS.contains(&t.as_str())) {
                    b.edge(&me, "reads", format!("table:{t}"), Some(&q.name));
                }
                for t in &q.writes {
                    b.edge(&me, "writes", format!("table:{t}"), Some(&q.name));
                }
            }
            // `cx.flags` reads its table without a query of the script's own.
            if let Some(t) = &s.flags {
                b.edge(&me, "reads", format!("table:{t}"), Some("cx.flags"));
            }
            for w in &s.watch {
                let key = w.key.as_ref().map(|(col, k)| match k {
                    WatchKey::ActorId => format!("{col} = actor.id"),
                    WatchKey::ActorSub => format!("{col} = actor.sub"),
                    WatchKey::Input(f) => format!("{col} = {f}"),
                });
                b.edge(&me, "watches", format!("table:{}", w.table), key.as_deref());
            }
            for j in &s.jobs {
                b.edge(&me, "enqueues", format!("job:{j}"), None);
            }
            if let Some(page) = &s.form {
                let page = app.specs.iter().find(|p| &p.id == page).map_or(format!("script:{page}"), node_of);
                b.edge(&me, "shows_form", page, None);
            }
            if let Some(l) = &s.layout {
                b.edge(&me, "uses_layout", format!("layout:{l}"), None);
            }
            let uses = &links.scripts[&s.id];
            for h in &uses.helpers {
                b.edge(&me, "uses_helper", format!("helper:{h}"), None);
            }
            for p in &uses.partials {
                b.edge(&me, "uses_partial", format!("partial:{}", partial_name(p)), None);
            }
            for t in &uses.types {
                b.edge(&me, "uses_type", format!("type:{t}"), None);
            }
            let local: Names = s.types.iter().filter(|t| !t.shared).map(|t| t.name.clone()).collect();
            let type_id = |n: &String| if local.contains(n) { format!("type:{}.{n}", s.id) } else { format!("type:{n}") };
            for t in s.types.iter().filter(|t| !t.shared) {
                let fields = t.fields.iter().map(|f| f.name.clone()).collect();
                let id = b.node("type", &format!("{}.{}", s.id, t.name), &t.name, vec![("file", Val::Text(s.file.clone())), ("fields", Val::List(fields))]);
                b.edge(&me, "uses_type", id.clone(), None);
                for n in type_names(&t.fields) {
                    b.edge(&id, "uses_type", type_id(n), None);
                }
            }
            if let ActorRule::Roles(roles) = &s.actor {
                for r in roles {
                    let role = b.node("role", r, r, Vec::new());
                    b.edge(&me, "requires_role", role, None);
                }
            }
            for r in &s.limit_unless_role {
                let role = b.node("role", r, r, Vec::new());
                b.edge(&me, "unlimited_role", role, None);
            }
            for h in &s.http {
                let host = b.node("http_host", &h.host, &h.host, Vec::new());
                b.edge(&me, "calls_host", host, None);
            }
        }
        let error_page = app.error_page.as_ref().map(|_| ("error", vec![("file", Val::Text("layouts/error.html".into())), ("app_wide", Val::Yes)]));
        for (name, attrs) in app.layouts.keys().map(|n| (n.as_str(), vec![("file", Val::Text(format!("layouts/{n}.html")))])).chain(error_page) {
            let id = b.node("layout", name, name, attrs);
            let uses = if name == "error" { &links.error_page } else { &links.layouts[name] };
            for p in uses {
                b.edge(&id, "uses_partial", format!("partial:{}", partial_name(p)), None);
            }
        }
        for (file, uses) in &links.partials {
            let id = b.node("partial", partial_name(file), partial_name(file), vec![("file", Val::Text(format!("partials/{file}")))]);
            for p in uses {
                b.edge(&id, "uses_partial", format!("partial:{}", partial_name(p)), None);
            }
        }
        for (stem, uses) in &links.helpers {
            let mut attrs = vec![("file", Val::Text(format!("helpers/{stem}.rs")))];
            if has_helper_test(app, stem) {
                attrs.push(("tests", Val::Text(format!("helpers/{stem}_test.rs"))));
            }
            let id = b.node("helper", stem, stem, attrs);
            for h in &uses.helpers {
                b.edge(&id, "uses_helper", format!("helper:{h}"), None);
            }
            for t in &uses.types {
                b.edge(&id, "uses_type", format!("type:{t}"), None);
            }
        }
        for t in &app.shared_types {
            let fields = t.fields.iter().map(|f| f.name.clone()).collect();
            let id = b.node("type", &t.name, &t.name, vec![("file", Val::Text("types.toml".into())), ("fields", Val::List(fields))]);
            for n in type_names(&t.fields) {
                b.edge(&id, "uses_type", format!("type:{n}"), None);
            }
        }
        let scripts_own = app.specs.iter().flat_map(|s| s.invariants.iter().map(move |i| (Some(s), i)));
        for (of, inv) in app.invariants.iter().map(|i| (None, i)).chain(scripts_own) {
            let base = of.map_or_else(|| slug(&inv.name), |s| format!("{}.{}", s.id, slug(&inv.name)));
            let name = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}_{n}") }).find(|n| !b.nodes.contains_key(&format!("invariant:{n}")));
            let file = of.map_or_else(|| app.invariant_files.get(&inv.name).map_or("kumi.toml", String::as_str), |s| s.file.as_str());
            let mut attrs = vec![("file", Val::Text(file.into())), ("sql", Val::Text(inv.sql.clone()))];
            attrs.extend(of.map(|s| ("only_for", Val::Text(s.id.clone()))));
            let id = b.node("invariant", &name.unwrap_or(base), &inv.name, attrs);
            // One the database cannot read is a problem of its own, and has been reported.
            for t in catalog.reads_of(&inv.sql).unwrap_or_default() {
                b.edge(&id, "checks_table", format!("table:{t}"), None);
            }
        }
        for (name, sql) in auth_queries(app) {
            let id = b.node("auth", &name, &name, vec![("file", Val::Text("kumi.toml".into()))]);
            for t in catalog.reads_of(&sql).unwrap_or_default() {
                b.edge(&id, "reads", format!("table:{t}"), None);
            }
        }
        // Written down in lower case there; here as the database has them.
        let named = |t: &str| catalog.tables.keys().find(|k| k.eq_ignore_ascii_case(t));
        for (table, column, parent) in affected::references(&app.schema) {
            if let (Some(table), Some(parent)) = (named(&table), named(&parent)) {
                b.edge(&format!("table:{table}"), "references", format!("table:{parent}"), column.as_deref());
            }
        }
        // Kumi's own tables are there when a script of the app uses one.
        let used: Names = b.edges.keys().filter_map(|(_, _, to)| to.strip_prefix("table:")).map(str::to_string).collect();
        for (name, t) in &catalog.tables {
            let system = name.starts_with("kumi_");
            if system && !used.contains(name) {
                continue;
            }
            let columns = t.columns.iter().map(|c| (c.name.clone(), c.ty.clone(), c.notnull || c.pk, c.pk)).collect();
            let mut attrs = vec![("columns", Val::Columns(columns))];
            attrs.extend(t.view.then_some(("view", Val::Yes)));
            attrs.extend(system.then_some(("system", Val::Yes)));
            b.node("table", name, name, attrs);
        }
        let Builder { nodes, edges } = b;
        let mut unresolved = Vec::new();
        let mut kept = Vec::new();
        for ((from, kind, to), via) in edges {
            match nodes.contains_key(&to) {
                true => kept.push(Edge { from, to, kind, via }),
                false => unresolved.push(format!("{from} {kind} {to}")),
            }
        }
        let rank = |k: &str| KINDS.iter().position(|x| *x == k).unwrap_or(KINDS.len());
        let mut nodes: Vec<Node> = nodes.into_values().collect();
        nodes.sort_by(|a, b| rank(a.kind).cmp(&rank(b.kind)).then_with(|| a.id.cmp(&b.id)));
        Graph { app: app.name.clone(), nodes, edges: kept, unresolved, unverified }
    }

    /// The share of the graph's edges that is proven, in percent: an edge of a script whose
    /// checks failed is not, and one that leads nowhere is not. Rounded down, so that 100
    /// means all of them.
    fn verified_pct(&self) -> f64 {
        let bad: BTreeSet<&str> = self.unverified.iter().map(String::as_str).collect();
        let of_script = |id: &str| id.split_once(':').map_or("", |(_, n)| n).to_string();
        let proven = self.edges.iter().filter(|e| !bad.contains(of_script(&e.from).as_str())).count();
        // A script that did not even load has no edges to count: it counts as one of its own.
        let all = self.edges.len() + self.unresolved.len() + self.unverified.len();
        if all == 0 { 100.0 } else { (proven as f64 * 1000.0 / all as f64).floor() / 10.0 }
    }

    fn into<'a>(&'a self, to: &'a str, kind: &'a str) -> impl Iterator<Item = &'a Edge> {
        self.edges.iter().filter(move |e| e.to == to && e.kind == kind)
    }

    fn from<'a>(&'a self, from: &'a str, kind: &'a str) -> impl Iterator<Item = &'a Edge> {
        self.edges.iter().filter(move |e| e.from == from && e.kind == kind)
    }

    fn label<'a>(&'a self, id: &'a str) -> &'a str {
        self.nodes.iter().find(|n| n.id == id).map_or(id, |n| n.label.as_str())
    }

    fn json(&self) -> String {
        let mut o = String::from("{\"app\":");
        json::str_into(&mut o, &self.app);
        let _ = write!(o, ",\"kumi\":\"{}\",\n\"nodes\":[", env!("CARGO_PKG_VERSION"));
        for (i, n) in self.nodes.iter().enumerate() {
            o.push_str(if i == 0 { "\n" } else { ",\n" });
            o.push_str("{\"id\":");
            json::str_into(&mut o, &n.id);
            let _ = write!(o, ",\"kind\":\"{}\",\"label\":", n.kind);
            json::str_into(&mut o, &n.label);
            for (k, v) in &n.attrs {
                let _ = write!(o, ",\"{k}\":");
                match v {
                    Val::Text(t) => json::str_into(&mut o, t),
                    Val::List(l) => list_into(&mut o, l),
                    Val::Yes => o.push_str("true"),
                    Val::Columns(cols) => {
                        o.push('[');
                        for (i, (name, ty, notnull, pk)) in cols.iter().enumerate() {
                            o.push_str(if i == 0 { "{\"name\":" } else { ",{\"name\":" });
                            json::str_into(&mut o, name);
                            if !ty.is_empty() {
                                o.push_str(",\"type\":");
                                json::str_into(&mut o, ty);
                                let _ = write!(o, ",\"nullable\":{}", !notnull);
                            }
                            o.push_str(if *pk { ",\"pk\":true}" } else { "}" });
                        }
                        o.push(']');
                    }
                }
            }
            o.push('}');
        }
        o.push_str("\n],\n\"edges\":[");
        for (i, e) in self.edges.iter().enumerate() {
            o.push_str(if i == 0 { "\n" } else { ",\n" });
            o.push_str("{\"from\":");
            json::str_into(&mut o, &e.from);
            o.push_str(",\"to\":");
            json::str_into(&mut o, &e.to);
            let _ = write!(o, ",\"kind\":\"{}\"", e.kind);
            if !e.via.is_empty() {
                o.push_str(",\"via\":");
                list_into(&mut o, &e.via);
            }
            o.push('}');
        }
        let _ = write!(
            o,
            "\n],\n\"stats\":{{\"nodes\":{},\"edges\":{},\"verified_pct\":{:.1},\"unresolved_refs\":{}",
            self.nodes.len(),
            self.edges.len(),
            self.verified_pct(),
            self.unresolved.len()
        );
        for (name, counts) in [("node_kinds", count(self.nodes.iter().map(|n| n.kind))), ("edge_kinds", count(self.edges.iter().map(|e| e.kind)))] {
            let list: Vec<String> = counts.iter().map(|(k, n)| format!("\"{k}\":{n}")).collect();
            let _ = write!(o, ",\"{name}\":{{{}}}", list.join(","));
        }
        o.push_str("},\n\"unresolved\":");
        list_into(&mut o, &self.unresolved);
        o.push_str(",\"unverified\":");
        list_into(&mut o, &self.unverified);
        o.push('}');
        o
    }

    /// The graph for a terminal: the tables with how much hangs on each, the shards with the
    /// tables they use, the jobs with who queues them, and the live pages with what they watch.
    fn summary(&self) -> String {
        let mut o = format!(
            "{}: {} nodes, {} edges · {:.1}% verified by the checks, {} unresolved\n",
            self.app,
            self.nodes.len(),
            self.edges.len(),
            self.verified_pct(),
            self.unresolved.len()
        );
        let of_kind = |k: &'static str| self.nodes.iter().filter(move |n| n.kind == k);
        let mut section = |title: String, head: &str, rows: Vec<String>| {
            if rows.is_empty() {
                return;
            }
            let _ = write!(o, "\n{}\n", format!("{title:<24}{head}").trim_end());
            for r in rows.iter().take(ROWS) {
                let _ = writeln!(o, "  {}", r.trim_end());
            }
            if rows.len() > ROWS {
                let _ = writeln!(o, "  and {} more (--json has them all)", rows.len() - ROWS);
            }
        };
        let mut tables: Vec<(usize, String)> = of_kind("table")
            .map(|n| {
                let c = |k| self.into(&n.id, k).count();
                let (r, w, l, i) = (c("reads"), c("writes"), c("watches"), c("checks_table"));
                (r + w + l + i, format!("{:<22}{r:>7}{w:>9}{l:>9}{i:>12}", n.label))
            })
            .collect();
        // The ones most hangs on first.
        tables.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        section(format!("tables ({})", tables.len()), "readers  writers  watched  invariants", tables.into_iter().map(|(_, r)| r).collect());
        let mut shards: BTreeMap<&str, (usize, BTreeSet<&str>, BTreeSet<&str>)> = BTreeMap::new();
        for n in self.nodes.iter().filter(|n| matches!(n.kind, "script" | "live" | "job")) {
            let e = shards.entry(n.label.split('/').next().unwrap_or("")).or_default();
            e.0 += 1;
            e.1.extend(self.from(&n.id, "reads").map(|e| e.to.trim_start_matches("table:")));
            e.2.extend(self.from(&n.id, "writes").map(|e| e.to.trim_start_matches("table:")));
        }
        let some = |names: &BTreeSet<&str>| match names.len() {
            0 => "nothing".to_string(),
            n if n > 8 => format!("{}, and {} more", names.iter().take(8).copied().collect::<Vec<_>>().join(", "), n - 8),
            _ => names.iter().copied().collect::<Vec<_>>().join(", "),
        };
        let rows = shards.iter().map(|(name, (n, r, w))| format!("{:<22}{n:>3} scripts · writes {} · reads {}", name, some(w), some(r))).collect();
        section(format!("shards ({})", shards.len()), "", rows);
        let jobs: Vec<String> = of_kind("job")
            .map(|n| {
                let by: BTreeSet<&str> = self.into(&n.id, "enqueues").map(|e| self.label(&e.from)).collect();
                let when = n.attrs.iter().find_map(|(k, v)| match v {
                    Val::Text(t) if *k == "schedule" => Some(t.clone()),
                    _ => None,
                });
                let queued = (!by.is_empty()).then(|| format!("queued by {}", some(&by)));
                format!("{:<30} {}", n.label, when.into_iter().chain(queued).collect::<Vec<_>>().join(" · "))
            })
            .collect();
        section(format!("jobs ({})", jobs.len()), "", jobs);
        let live: Vec<String> = of_kind("live")
            .map(|n| {
                let on: Vec<String> = self
                    .from(&n.id, "watches")
                    .map(|e| format!("{}{}", self.label(&e.to), if e.via.is_empty() { String::new() } else { format!(" ({})", e.via.join(", ")) }))
                    .collect();
                format!("{:<30} watches {}", n.label, on.join(", "))
            })
            .collect();
        section(format!("live pages ({})", live.len()), "", live);
        let kinds: Vec<String> = count(self.edges.iter().map(|e| e.kind)).iter().map(|(k, n)| format!("{k} {n}")).collect();
        let _ = write!(o, "\nedges: {}\n", kinds.join(" · "));
        for (what, names) in [("unresolved", &self.unresolved), ("not verified, its checks failed (`kumi check`)", &self.unverified)] {
            if !names.is_empty() {
                let _ = writeln!(o, "{what}: {}", crate::land::short_list(names.iter(), 10));
            }
        }
        o.push_str("next: `kumi impact <name>` for what a change to one of them reaches, `kumi graph --json` for all of it\n");
        o
    }
}

fn count<'a>(kinds: impl Iterator<Item = &'a str>) -> BTreeMap<&'a str, usize> {
    let mut out = BTreeMap::new();
    for k in kinds {
        *out.entry(k).or_insert(0) += 1;
    }
    out
}

fn list_into(o: &mut String, items: &[String]) {
    o.push('[');
    for (i, x) in items.iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        json::str_into(o, x);
    }
    o.push(']');
}

pub fn has_helper_test(app: &App, stem: &str) -> bool {
    app.helper_tests.iter().any(|(t, _, _)| t.strip_suffix("_test") == Some(stem))
}

// ---------------------------------------------------------------------------------------
// The commands
// ---------------------------------------------------------------------------------------

/// The app with its SQL described, its catalog opened (in parallel with `sql::check` for SQLite),
/// and the scripts whose checks failed. A problem with the app as a whole is printed and ends
/// the command.
fn load_checked_with_catalog(root: &Path, as_json: bool) -> Result<(App, Catalog, Vec<String>), i32> {
    let mut d = Diags::default();
    let stop = |mut d: Diags| {
        d.list.retain(|x| x.severity == Severity::Error);
        d.print(as_json);
        eprintln!("kumi: {} problem{} found", d.list.len(), if d.list.len() == 1 { "" } else { "s" });
        1
    };
    let Some(mut app) = spec::load(root, &mut d) else { return Err(stop(d)) };
    let app_wide = |d: &Diags| d.list.iter().any(|x| x.severity == Severity::Error && !x.file.trim_start_matches("./").starts_with("scripts/"));
    if app_wide(&d) {
        return Err(stop(d));
    }
    let catalog_res = if app.database == Database::Sqlite {
        let schema = app.schema.clone();
        let needs_sys = names_system_table(&app);
        std::thread::scope(|sc| {
            let handle = sc.spawn(move || Catalog::open_sqlite(&schema, needs_sys));
            crate::sql::check(&mut app, &BTreeSet::new(), &mut d);
            handle.join().unwrap()
        })
    } else {
        crate::sql::check(&mut app, &BTreeSet::new(), &mut d);
        Catalog::open(&app)
    };
    if app_wide(&d) {
        return Err(stop(d));
    }
    let bad: Names = d
        .list
        .iter()
        .filter(|x| x.severity == Severity::Error)
        .filter_map(|x| {
            let mut parts = x.file.trim_start_matches("./").strip_prefix("scripts/")?.split('/');
            Some(format!("{}/{}", parts.next()?, parts.next()?))
        })
        .collect();
    let catalog = catalog_res.map_err(|e| {
        eprintln!("kumi: {}: {e}", schema_file(&app));
        1
    })?;
    Ok((app, catalog, bad.into_iter().collect()))
}

fn open(root: &Path, as_json: bool) -> Result<(App, Links, Catalog, Vec<String>), i32> {
    let (app, catalog, bad) = load_checked_with_catalog(root, as_json)?;
    let links = Links::of(&app, &Names::new());
    Ok((app, links, catalog, bad))
}

/// `kumi graph [--json]`.
pub fn command(root: &Path, as_json: bool) -> i32 {
    let (app, links, catalog, bad) = match open(root, as_json) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let g = Graph::of(&app, &links, &catalog, bad);
    if as_json {
        println!("{}", g.json());
    } else {
        print!("{}", g.summary());
    }
    0
}

/// One entry of a section of `kumi impact`: a name, and what ties it to the target.
struct Item {
    name: String,
    via: Vec<String>,
}

/// What a change to one thing reaches.
#[derive(Default)]
struct Impact {
    target: String,
    /// What the target is, in a few words.
    about: String,
    /// Key in JSON, title in text, whether the names are scripts, entries.
    sections: Vec<(&'static str, &'static str, bool, Vec<Item>)>,
    files: Names,
    /// The scripts (and `helpers/<name>` tests) that verify a change.
    tests: Names,
    test: String,
    notes: Vec<String>,
}

fn items<'a>(g: &'a Graph, edges: impl Iterator<Item = &'a Edge>, far: impl Fn(&'a Edge) -> &'a str) -> Vec<Item> {
    let mut out: Vec<Item> = edges.map(|e| Item { name: g.label(far(e)).to_string(), via: e.via.clone() }).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn missing_target(kind: &str, name: &str, known: &[&str]) -> String {
    let near = crate::diag::nearest(name, known).map(|n| format!("did you mean `{kind}:{n}`? ")).unwrap_or_default();
    let list = crate::land::short_list(known.iter().map(|x| x.to_string()).collect::<Vec<_>>().iter(), 12);
    let list = if list.is_empty() { format!("this app has no {kind}") } else { format!("this app has: {list}") };
    format!("there is no {kind} `{name}`\n  fix: {near}{list}")
}

/// Resolve `<table>.<column>` directly against the catalog without constructing the full graph.
fn resolve_column_in_catalog(catalog: &Catalog, name: &str) -> Result<(String, String), String> {
    let (t, c) = name
        .split_once('.')
        .ok_or_else(|| format!("`{name}` is not a column\n  fix: write it as column:<table>.<column>, for example column:invoices.total"))?;
    let Some((table_name, table)) = catalog.tables.iter().find(|(k, _)| k.eq_ignore_ascii_case(t)) else {
        let known: Vec<&str> = catalog.tables.keys().filter(|k| !k.starts_with("kumi_")).map(String::as_str).collect();
        return Err(missing_target("table", t, &known));
    };
    match table.columns.iter().find(|col| col.name.eq_ignore_ascii_case(c)) {
        Some(col) => Ok((table_name.clone(), col.name.clone())),
        None => {
            let cols: Vec<&str> = table.columns.iter().map(|col| col.name.as_str()).collect();
            Err(missing_target("column", name, &cols))
        }
    }
}

/// The names the words of a command stand for: the ids of the nodes, or `column:<table>.<column>`.
fn resolve(g: &Graph, want: &str) -> Result<String, String> {
    let has = |id: &str| g.nodes.iter().any(|n| n.id == id);
    let columns = |t: &str| -> Vec<&String> {
        let table = g.nodes.iter().find(|n| n.kind == "table" && n.label.eq_ignore_ascii_case(t));
        let attrs = table.into_iter().flat_map(|n| &n.attrs);
        attrs.filter_map(|(_, v)| if let Val::Columns(c) = v { Some(c.iter().map(|x| &x.0)) } else { None }).flatten().collect()
    };
    let labels = |kinds: &[&str]| -> Vec<&str> { g.nodes.iter().filter(|n| kinds.contains(&n.kind)).map(|n| n.label.as_str()).collect() };
    let column = |name: &str| -> Result<String, String> {
        let (t, c) = name
            .split_once('.')
            .ok_or_else(|| format!("`{name}` is not a column\n  fix: write it as column:<table>.<column>, for example column:invoices.total"))?;
        let cols = columns(t);
        if cols.is_empty() {
            return Err(missing_target("table", t, &labels(&["table"])));
        }
        match cols.iter().find(|x| x.eq_ignore_ascii_case(c)) {
            Some(x) => Ok(format!("column:{}.{x}", g.nodes.iter().find(|n| n.kind == "table" && n.label.eq_ignore_ascii_case(t)).map_or(t, |n| &n.label))),
            None => Err(missing_target("column", name, &cols.iter().map(|x| x.as_str()).collect::<Vec<_>>())),
        }
    };
    let script = |name: &str, kind: &str| -> Result<String, String> {
        let name = name.trim_start_matches("scripts/").trim_end_matches('/');
        let ids = ["script", "live", "job"].map(|k| format!("{k}:{name}"));
        ids.into_iter().find(|id| has(id)).ok_or_else(|| missing_target(kind, name, &labels(if kind == "job" { &["job"] } else { &["script", "live", "job"] })))
    };
    if let Some((kind, name)) = want.split_once(':') {
        return match kind {
            "column" => column(name),
            "script" | "job" | "live" | "page" | "action" => script(name, if kind == "job" { "job" } else { "script" }),
            _ => {
                let kind = if kind == "host" { "http_host" } else { kind };
                let Some(kind) = KINDS.iter().find(|k| **k == kind) else {
                    return Err(format!("there is no kind `{kind}`\n  fix: the kinds are column, {}", KINDS.join(", ")));
                };
                let name = if *kind == "partial" { partial_name(name) } else { name };
                let found =
                    g.nodes.iter().find(|n| n.kind == *kind && (n.id[kind.len() + 1..].eq_ignore_ascii_case(name) || n.label.eq_ignore_ascii_case(name)));
                found.map(|n| n.id.clone()).ok_or_else(|| missing_target(kind, name, &labels(&[*kind])))
            }
        };
    }
    if want.contains('/') {
        // A path as an editor or a diagnostic gives it: the thing that file holds.
        let path = want.trim_start_matches("./");
        let stem = |p: &str| p.rsplit_once('.').map_or(p, |(s, _)| s).to_string();
        for (folder, kind) in [("helpers/", "helper"), ("partials/", "partial"), ("layouts/", "layout")] {
            if let Some(file) = path.strip_prefix(folder) {
                return resolve(g, &format!("{kind}:{}", stem(file)));
            }
        }
        if path.starts_with("invariants/") {
            let found: Vec<String> = g
                .nodes
                .iter()
                .filter(|n| n.kind == "invariant" && n.attrs.iter().any(|(k, v)| *k == "file" && matches!(v, Val::Text(t) if t == path)))
                .map(|n| n.id.clone())
                .collect();
            return match found.as_slice() {
                [one] => Ok(one.clone()),
                [] => Err(missing_target("invariant", path, &labels(&["invariant"]))),
                several => Err(format!("`{want}` is several things: {}\n  fix: name one of them", crate::land::short_list(several.iter(), 12))),
            };
        }
        if has(&format!("queries:{path}")) {
            return Ok(format!("queries:{path}"));
        }
        let mut parts = path.trim_start_matches("scripts/").split('/');
        return script(&format!("{}/{}", parts.next().unwrap_or(""), parts.next().unwrap_or("")), "script");
    }
    let mut found: Vec<String> = g
        .nodes
        .iter()
        .filter(|n| {
            let last = matches!(n.kind, "script" | "live" | "job").then(|| n.label.split_once('/').map_or("", |(_, x)| x));
            n.label.eq_ignore_ascii_case(partial_name(want)) || n.label.eq_ignore_ascii_case(want) || last == Some(want) || n.id.ends_with(&format!(":{want}"))
        })
        .map(|n| n.id.clone())
        .collect();
    if found.is_empty() {
        if want.contains('.') {
            return column(want);
        }
        for t in labels(&["table"]) {
            found.extend(columns(t).into_iter().filter(|c| c.eq_ignore_ascii_case(want)).map(|c| format!("column:{t}.{c}")));
        }
    }
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => {
            let all: Vec<&str> = g.nodes.iter().filter(|n| n.kind != "invariant").map(|n| n.label.as_str()).collect();
            let near = crate::diag::nearest(want, &all).map(|n| format!("did you mean `{n}`? ")).unwrap_or_default();
            Err(format!(
                "nothing in this app is called `{want}`\n  fix: {near}a target is table:<name>, column:<table>.<column>, script:<shard>/<name>, job:, role:, helper:, partial:, layout:, type:, http_host: or invariant:<name>; `kumi graph` lists them"
            ))
        }
        several => Err(format!("`{want}` is several things: {}\n  fix: name one of them", crate::land::short_list(several.iter(), 12))),
    }
}

/// `kumi impact <target> [--json]`.
pub fn impact_command(root: &Path, rest: &[String], as_json: bool) -> i32 {
    let [want] = rest else {
        eprintln!(
            "kumi: impact takes one name\n  fix: `kumi impact table:<name>`, column:<table>.<column>, script:<shard>/<name>, role:, helper:, partial:, layout:, job: or type:<name>; a bare name is looked up in all of them"
        );
        return 2;
    };
    let (app, catalog, bad) = match load_checked_with_catalog(root, as_json) {
        Ok(x) => x,
        Err(code) => return code,
    };
    // Direct path for `column:<table>.<column>`: avoids building `Links` and the full `Graph`
    // (which would otherwise prepare every invariant and auth query a second time).
    if let Some(col_arg) = want.strip_prefix("column:") {
        let (table, column) = match resolve_column_in_catalog(&catalog, col_arg) {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("kumi: {e}");
                return 1;
            }
        };
        let i = impact_column(&app, &catalog, &bad, &table, &column);
        if as_json {
            println!("{}", i.json());
        } else {
            print!("{}", i.text(&app));
        }
        return 0;
    }
    let links = Links::of(&app, &Names::new());
    let g = Graph::of(&app, &links, &catalog, bad);
    let id = match resolve(&g, want) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 1;
        }
    };
    let i = impact(&app, &links, &catalog, &g, &id);
    if as_json {
        println!("{}", i.json());
    } else {
        print!("{}", i.text(&app));
    }
    0
}

/// The app's own files that name a table, or a column of it: rows a schema change must still fit.
fn naming_files(app: &App, table: &str, column: Option<&str>) -> Names {
    let table_lower = table.to_ascii_lowercase();
    let col_lower = column.map(str::to_ascii_lowercase);
    let fits = |sql: &str| sql_has_word(sql, &table_lower) && col_lower.as_deref().is_none_or(|c| sql_has_word(sql, c));
    let mut out = Names::new();
    let base_schema = schema_file(app);
    let mut matched_schema_part = false;
    for part in crate::spec::schema_parts(&app.root).unwrap_or_default() {
        if let Ok(p) = part.strip_prefix(&app.root)
            && std::fs::read_to_string(&part).is_ok_and(|sql| fits(&sql))
        {
            out.insert(p.display().to_string());
            matched_schema_part = true;
        }
    }
    if !matched_schema_part || std::fs::read_to_string(app.root.join(base_schema)).is_ok_and(|sql| fits(&sql)) {
        out.insert(base_schema.to_string());
    }
    for inv in &app.invariants {
        if fits(&inv.sql) {
            let file = app.invariant_files.get(&inv.name).map_or("kumi.toml", String::as_str);
            out.insert(file.to_string());
        }
    }
    for (fname, sql) in &app.fixtures {
        if fits(sql) {
            let fx_file = format!("fixtures/{fname}.sql");
            if app.root.join(&fx_file).is_file() {
                out.insert(fx_file);
            } else {
                out.insert("kumi.toml".into());
            }
        }
    }
    if auth_queries(app).iter().any(|(_, sql)| fits(sql)) {
        out.insert("kumi.toml".into());
    }
    if !app.seed_parts.is_empty() {
        for (file, sql) in &app.seed_parts {
            if fits(sql) {
                out.insert(file.clone());
            }
        }
    } else if let (Some(file), Some(sql)) = (&app.seed_file, &app.seed)
        && fits(sql)
    {
        out.insert(file.clone());
    }
    out
}

fn finalize_impact(app: &App, unverified: &[String], kind: &str, mut i: Impact) -> Impact {
    i.sections.retain(|s| !s.3.is_empty());
    // The scripts named above are where a change continues.
    let named = i.sections.iter().filter(|s| s.2 && !matches!(kind, "script" | "live" | "job")).flat_map(|s| &s.3).map(|x| x.name.clone());
    let named: Names = named.filter(|n| kind != "invariant" || i.tests.contains(n)).collect();
    if matches!(kind, "role" | "http_host") {
        i.tests = named.clone();
    }
    for s in app.specs.iter().filter(|s| named.contains(&s.id)) {
        i.files.extend(files_of(s).into_iter().filter(|f| !f.ends_with(".html") || !matches!(kind, "table" | "column" | "invariant" | "http_host" | "role")));
    }
    if !unverified.is_empty() {
        i.notes.push(format!("not verified, their checks fail: {} (`kumi check` says why)", crate::land::short_list(unverified.iter(), 6)));
    }
    i.tests = affected::with_forms(app, i.tests);
    i.test = test_command(app, &i.tests);
    i
}

fn impact_column(app: &App, catalog: &Catalog, unverified: &[String], table: &str, column: &str) -> Impact {
    let mut i = Impact { target: format!("column:{table}.{column}"), ..Impact::default() };
    let ty = catalog.tables.get(table).and_then(|t| t.columns.iter().find(|c| c.name == column));
    i.about = ty.map_or(String::new(), |c| {
        let null = if c.pk {
            " primary key"
        } else if c.notnull {
            " not null"
        } else {
            ""
        };
        format!("{}{null}", c.ty.to_lowercase()).trim().to_string()
    });
    let table_lower = table.to_ascii_lowercase();
    let column_lower = column.to_ascii_lowercase();
    let (mut reads, mut writes, mut live) = (Vec::new(), Vec::new(), Vec::new());
    for s in &app.specs {
        let (mut r, mut w) = (Vec::new(), Vec::new());
        for q in &s.queries {
            let (qr, qw) = catalog.column_use(q, table, column, &column_lower);
            if qr {
                r.push(q.name.clone());
            }
            if qw {
                w.push(q.name.clone());
            }
        }
        let keyed = s.watch.iter().any(|x| x.table == table && x.key.as_ref().is_some_and(|(c, _)| c == column));
        if s.live && s.watch.iter().any(|x| x.table == table) && (keyed || !r.is_empty()) {
            live.push(Item { name: s.id.clone(), via: if keyed { vec!["watched by it".into()] } else { Vec::new() } });
        }
        if !r.is_empty() {
            reads.push(Item { name: s.id.clone(), via: r });
        }
        if !w.is_empty() {
            writes.push(Item { name: s.id.clone(), via: w });
        }
    }
    i.sections.push(("reads", "read by", true, reads));
    i.sections.push(("writes", "set by", true, writes));
    i.sections.push(("live", "live pages", true, live));
    let checked = app.invariants.iter().chain(app.specs.iter().flat_map(|s| &s.invariants)).filter(|x| {
        if !catalog.has_views
            && (!contains_ascii_ci(&x.sql, table_lower.as_bytes()) || (!contains_ascii_ci(&x.sql, column_lower.as_bytes()) && !x.sql.contains('*')))
        {
            return false;
        }
        match catalog.column_touches(&x.sql, table, column) {
            Some((r, u, _)) => r || u,
            None => sql_has_word(&x.sql, &table_lower) && names_column(&x.sql, &column_lower),
        }
    });
    i.files = naming_files(app, table, Some(column));
    i.sections.push(("invariants", "invariants", false, checked.map(|x| Item { name: x.name.clone(), via: Vec::new() }).collect()));
    // As for the whole table: a stricter column stops rows that never named it.
    i.tests = affected::by_tables(app, &Names::from([table.to_string()]), &[&app.schema]);
    finalize_impact(app, unverified, "column", i)
}

fn impact(app: &App, links: &Links, catalog: &Catalog, g: &Graph, id: &str) -> Impact {
    let (kind, name) = id.split_once(':').unwrap_or(("", id));
    if kind == "column" {
        let (table, column) = name.split_once('.').unwrap_or((name, ""));
        return impact_column(app, catalog, &g.unverified, table, column);
    }
    let mut i = Impact { target: id.to_string(), ..Impact::default() };
    let one = || Names::from([name.to_string()]);
    let attr = |key: &str| {
        let node = g.nodes.iter().find(|n| n.id == id);
        node.and_then(|n| {
            n.attrs.iter().find_map(|(k, v)| match v {
                Val::Text(t) if *k == key => Some(t.clone()),
                _ => None,
            })
        })
    };
    let tables = |name: &str| affected::by_tables(app, &Names::from([name.to_string()]), &[&app.schema]);
    match kind {
        "table" => {
            let columns = catalog.tables.get(name).map_or(0, |t| t.columns.len());
            i.about = format!("{columns} columns");
            for (key, title, edge) in [("reads", "read by", "reads"), ("writes", "written by", "writes"), ("live", "live pages", "watches")] {
                let of_scripts = g.into(id, edge).filter(|e| !e.from.starts_with("auth:"));
                i.sections.push((key, title, true, items(g, of_scripts, |e| &e.from)));
            }
            i.sections.push(("invariants", "invariants", false, items(g, g.into(id, "checks_table"), |e| &e.from)));
            i.sections.push(("references", "references", false, items(g, g.from(id, "references"), |e| &e.to)));
            i.sections.push(("referenced_by", "referenced by", false, items(g, g.into(id, "references"), |e| &e.from)));
            i.sections.push(("auth", "says who a caller is", false, items(g, g.into(id, "reads").filter(|e| e.from.starts_with("auth:")), |e| &e.from)));
            i.files = naming_files(app, name, None);
            i.tests = tables(name);
        }
        "script" | "live" | "job" => {
            if let Some(s) = app.specs.iter().find(|s| s.id == name) {
                i.about = if s.kind == Kind::Job { route(s) } else { format!("{} · actor {}", route(s), s.actor.shown()) };
                for (key, title, edge) in [("reads", "reads", "reads"), ("writes", "writes", "writes"), ("watches", "watches", "watches")] {
                    i.sections.push((key, title, false, items(g, g.from(id, edge), |e| &e.to)));
                }
                // What its writes set off.
                let written: Names = g.from(id, "writes").map(|e| e.to.clone()).collect();
                let live: Names =
                    g.edges.iter().filter(|e| e.kind == "watches" && written.contains(&e.to) && e.from != id).map(|e| g.label(&e.from).to_string()).collect();
                i.sections.push(("live", "its writes push", true, live.into_iter().map(|name| Item { name, via: Vec::new() }).collect()));
                let held: Names = g.edges.iter().filter(|e| e.kind == "checks_table" && written.contains(&e.to)).map(|e| e.from.clone()).collect();
                let own = |n: &&Node| held.contains(&n.id) && !n.attrs.iter().any(|(k, v)| *k == "only_for" && matches!(v, Val::Text(t) if t != name));
                i.sections.push((
                    "invariants",
                    "invariants",
                    false,
                    g.nodes.iter().filter(own).map(|n| Item { name: n.label.clone(), via: Vec::new() }).collect(),
                ));
                let uses: Vec<Item> = g
                    .edges
                    .iter()
                    .filter(|e| e.from == id && !matches!(e.kind, "reads" | "writes" | "watches" | "enqueues"))
                    .map(|e| Item { name: e.to.clone(), via: Vec::new() })
                    .collect();
                i.sections.push(("uses", "uses", false, uses));
                i.sections.push(("enqueues", "queues", true, items(g, g.from(id, "enqueues"), |e| &e.to)));
                i.sections.push(("enqueued_by", "queued by", true, items(g, g.into(id, "enqueues"), |e| &e.from)));
                i.sections.push(("form_of", "shown again by", true, items(g, g.into(id, "shows_form"), |e| &e.from)));
                i.files = files_of(s).into_iter().collect();
                i.tests = affected::by_script(app, s, true);
            }
        }
        "queries" => {
            let users = items(g, g.into(id, "uses_query"), |e| &e.from);
            i.tests = users.iter().map(|u| u.name.clone()).collect();
            i.sections.push(("used_by", "used by", true, users));
            i.files.insert(name.to_string());
        }
        "helper" | "partial" | "layout" | "type" => {
            let edge = match kind {
                "helper" => "uses_helper",
                "partial" => "uses_partial",
                "layout" => "uses_layout",
                _ => "uses_type",
            };
            let is_script = |e: &&Edge| matches!(e.from.split(':').next(), Some("script" | "live" | "job"));
            let users = items(g, g.into(id, edge).filter(is_script), |e| &e.from);
            let between: Vec<Item> = g.into(id, edge).filter(|e| !is_script(e)).map(|e| Item { name: e.from.clone(), via: Vec::new() }).collect();
            let selected = match kind {
                "helper" => affected::by_helpers(app, links, &one()),
                "partial" => affected::by_partials(app, links, &Names::from([format!("{name}.html")])),
                "layout" if name == "error" => affected::everything(app),
                "layout" => affected::by_layouts(app, &one()),
                _ => match name.rsplit_once('.') {
                    Some((script, _)) => Names::from([script.to_string()]),
                    None => affected::by_types(app, links, &one()),
                },
            };
            let first: Names = users.iter().map(|u| u.name.clone()).collect();
            let through: Vec<Item> =
                selected.iter().filter(|s| !first.contains(*s) && !s.starts_with("helpers/")).map(|s| Item { name: s.clone(), via: Vec::new() }).collect();
            i.sections.push(("used_by", "used by", true, users));
            i.sections.push(("used_by_files", "used by", false, between));
            i.sections.push(("through", "through those", true, through));
            i.files.extend(attr("file"));
            i.files.extend(attr("tests"));
            i.about = attr("file").unwrap_or_default();
            i.tests = selected;
        }
        "role" => {
            i.sections.push(("required_by", "required by", true, items(g, g.into(id, "requires_role"), |e| &e.from)));
            i.sections.push(("unlimited_in", "not rate-limited in", true, items(g, g.into(id, "unlimited_role"), |e| &e.from)));
            // Examples that call a script as this role, where the script does not ask for it.
            let shown: Names = i.sections.iter().flat_map(|s| &s.3).map(|x| x.name.clone()).collect();
            let as_role = |s: &&Spec| s.examples.iter().any(|e| e.actor.as_ref().is_some_and(|a| a.role.as_deref() == Some(name)));
            let named = app.specs.iter().filter(as_role).filter(|s| !shown.contains(&s.id)).map(|s| Item { name: s.id.clone(), via: Vec::new() }).collect();
            i.sections.push(("in_examples", "in examples of", true, named));
        }
        "http_host" => i.sections.push(("called_by", "called by", true, items(g, g.into(id, "calls_host"), |e| &e.from))),
        "invariant" => {
            let checked: Names = g.from(id, "checks_table").map(|e| g.label(&e.to).to_lowercase()).collect();
            i.about = g.label(id).to_string();
            i.sections.push(("tables", "checks", false, items(g, g.from(id, "checks_table"), |e| &e.to)));
            let written: Names = g.from(id, "checks_table").map(|e| e.to.clone()).collect();
            let writers: Names = g.edges.iter().filter(|e| e.kind == "writes" && written.contains(&e.to)).map(|e| g.label(&e.from).to_string()).collect();
            let only = attr("only_for");
            i.tests = match &only {
                Some(s) => Names::from([s.clone()]),
                None => app.specs.iter().filter(|s| affected::held_by(s, &affected::example_words(app, s), &checked)).map(|s| s.id.clone()).collect(),
            };
            let writers = writers.into_iter().filter(|w| only.as_ref().is_none_or(|o| o == w)).map(|name| Item { name, via: Vec::new() }).collect();
            i.sections.push(("writers", "can break it", true, writers));
            i.files.extend(attr("file"));
        }
        _ => {
            i.about = "the queries that say who a caller is, run by the server before a script".into();
            i.sections.push(("tables", "reads", false, items(g, g.from(id, "reads"), |e| &e.to)));
            i.files.insert("kumi.toml".into());
            i.notes.push("no script's tests run these queries: try a request with a key or token after a change".into());
        }
    }
    finalize_impact(app, &g.unverified, kind, i)
}

/// The `kumi test` that runs these scripts: whole shards by their name, and the app when it is
/// all of them. Never leaves one out to be shorter.
pub fn test_command(app: &App, ids: &Names) -> String {
    let scripts = ids.iter().filter(|i| !i.starts_with("helpers/")).count();
    if scripts == app.specs.len() {
        return "kumi test".to_string();
    }
    if ids.is_empty() {
        return "kumi check".to_string();
    }
    let mut out = Vec::new();
    for (shard, mine, all) in by_shard(app, ids) {
        // Many scripts of one shard are tested faster together than by a pass each.
        if mine.len() == all || mine.len() > 5 || scripts > 24 {
            out.push(shard);
        } else {
            out.extend(mine.into_iter().map(|n| format!("{shard}/{n}")));
        }
    }
    format!("kumi test {}", out.join(" "))
}

/// The ids by shard, with how many scripts the shard has.
fn by_shard(app: &App, ids: &Names) -> Vec<(String, Vec<String>, usize)> {
    let mut out: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (shard, name) in ids.iter().filter_map(|i| i.split_once('/')) {
        out.entry(shard).or_default().push(name.to_string());
    }
    out.into_iter()
        .map(|(shard, names)| {
            let all = if shard == "helpers" { app.helper_tests.len() } else { app.specs.iter().filter(|s| s.shard == shard).count() };
            (shard.to_string(), names, all)
        })
        .collect()
}

/// `billing/{pay, refund}, customers/*`.
pub fn grouped(app: &App, ids: &Names, most: usize) -> String {
    let mut out = Vec::new();
    let mut left = most;
    for (shard, mine, all) in by_shard(app, ids) {
        if mine.len() == all && all > 2 {
            out.push(format!("{shard}/*"));
        } else if mine.len() > left {
            out.push(format!("{shard}/ ({} of {all})", mine.len()));
        } else if let [one] = mine.as_slice() {
            left -= 1;
            out.push(format!("{shard}/{one}"));
        } else {
            left -= mine.len();
            out.push(format!("{shard}/{{{}}}", mine.join(", ")));
        }
    }
    out.join(", ")
}

impl Impact {
    fn json(&self) -> String {
        let mut o = String::from("{\"target\":");
        json::str_into(&mut o, &self.target);
        if !self.about.is_empty() {
            o.push_str(",\"about\":");
            json::str_into(&mut o, &self.about);
        }
        for (key, _, _, list) in &self.sections {
            let _ = write!(o, ",\"{key}\":[");
            for (n, x) in list.iter().enumerate() {
                o.push_str(if n == 0 { "{\"name\":" } else { ",{\"name\":" });
                json::str_into(&mut o, &x.name);
                if !x.via.is_empty() {
                    o.push_str(",\"via\":");
                    list_into(&mut o, &x.via);
                }
                o.push('}');
            }
            o.push(']');
        }
        for (key, list) in [("files", &self.files), ("tests", &self.tests)] {
            let _ = write!(o, ",\"{key}\":");
            list_into(&mut o, &list.iter().cloned().collect::<Vec<_>>());
        }
        if !self.notes.is_empty() {
            o.push_str(",\"notes\":");
            list_into(&mut o, &self.notes);
        }
        o.push_str(",\"test\":");
        json::str_into(&mut o, &self.test);
        o.push('}');
        o
    }

    /// As much as fits: first with the queries by name, then without, then with long lists cut
    /// (and counted). What to run is always there in full.
    fn text(&self, app: &App) -> String {
        let mut last = String::new();
        for (via, most) in [(true, usize::MAX), (false, usize::MAX), (false, 40), (false, 16), (false, 6), (false, 0)] {
            last = self.text_with(app, via, most);
            if last.len() <= FITS {
                break;
            }
        }
        last
    }

    fn text_with(&self, app: &App, via: bool, most: usize) -> String {
        let mut o = self.target.clone();
        if !self.about.is_empty() {
            let _ = write!(o, " · {}", self.about);
        }
        o.push('\n');
        let mut cut = false;
        for (_, title, scripts, list) in &self.sections {
            let _ = write!(o, "  {title} ({}): ", list.len());
            let shown = |x: &Item| if via && !x.via.is_empty() { format!("{} [{}]", x.name, x.via.join(", ")) } else { x.name.clone() };
            if *scripts && (!via || list.iter().all(|x| x.via.is_empty())) {
                cut |= list.len() > most;
                o.push_str(&grouped(app, &list.iter().map(|x| x.name.clone()).collect(), most));
            } else {
                let most = most.max(3);
                let joint = if list.iter().any(|x| x.name.contains(' ')) { "; " } else { ", " };
                o.push_str(&list.iter().take(most).map(shown).collect::<Vec<_>>().join(joint));
                if list.len() > most {
                    cut = true;
                    let _ = write!(o, "{joint}and {} more", list.len() - most);
                }
            }
            o.push('\n');
        }
        fn script_id(file: &str) -> Option<&str> {
            let (id, _) = file.strip_prefix("scripts/")?.rsplit_once('/')?;
            id.contains('/').then_some(id)
        }
        let of_scripts: Names = self.files.iter().filter_map(|f| script_id(f).map(str::to_string)).collect();
        let mut files: Vec<String> = self.files.iter().filter(|f| script_id(f).is_none()).cloned().collect();
        if files.len() > most {
            cut = true;
            let more = files.len() - most;
            files.truncate(most);
            files.push(format!("and {more} more"));
        }
        if let [one] = of_scripts.iter().collect::<Vec<_>>().as_slice() {
            files.extend(self.files.iter().filter(|f| f.starts_with(&format!("scripts/{one}/"))).cloned());
        } else if !of_scripts.is_empty() {
            files.push(format!(
                "scripts/ of {}",
                if of_scripts.len() > most.min(24) { format!("the {} above", of_scripts.len()) } else { grouped(app, &of_scripts, most) }
            ));
        }
        if !files.is_empty() {
            let _ = writeln!(o, "  files: {}", files.join(", "));
        }
        for n in &self.notes {
            let _ = writeln!(o, "  note: {n}");
        }
        if cut {
            o.push_str("  note: long lists are cut; `--json` has every name\n");
        }
        let n = self.tests.len();
        let _ = writeln!(o, "  verify ({n} of {} scripts): {}", app.specs.len(), self.test);
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_of_sql_are_its_names() {
        let w = words("SELECT \"Total\" FROM invoices -- not customers\n WHERE note = 'from lines' /* users */ AND x=1");
        for yes in ["total", "invoices", "note", "x"] {
            assert!(w.contains(yes), "{yes}: {w:?}");
        }
        for no in ["customers", "lines", "users"] {
            assert!(!w.contains(no), "{no}: {w:?}");
        }
    }

    #[test]
    fn an_insert_says_its_columns() {
        let list = |sql: &str| inserted_columns(sql, "lines").map(|o| o.map(|n| n.into_iter().collect::<Vec<_>>().join(" ")));
        assert_eq!(list("INSERT INTO lines (id, Quantity) VALUES (1, 2)"), Some(Some("id quantity".into())));
        assert_eq!(list("INSERT OR IGNORE INTO \"lines\"(id) SELECT 1"), Some(Some("id".into())));
        assert_eq!(list("INSERT INTO lines AS l (id) VALUES (1)"), Some(Some("id".into())));
        assert_eq!(list("INSERT INTO lines VALUES (1, 2)"), Some(None));
        assert_eq!(list("INSERT INTO other (id) VALUES (1)"), None);
        assert_eq!(list("UPDATE lines SET quantity = 1"), None);
    }

    #[test]
    fn an_update_says_which_columns_it_sets() {
        let of = |sql: &str| assigned_columns(sql).into_iter().collect::<Vec<_>>().join(" ");
        assert_eq!(of("UPDATE t SET a = b, \"C\" = (SELECT x, y FROM z) WHERE d = 1"), "a c");
        assert_eq!(of("INSERT INTO t (a) VALUES (1) ON CONFLICT (a) DO UPDATE SET n = t.n + 1 -- , no = 1\n RETURNING id"), "n");
        assert_eq!(of("WITH x AS (UPDATE t SET a = a IS DISTINCT FROM 'set, q = 1', b = 2 RETURNING e) SELECT f FROM x"), "a b");
        assert_eq!(of("UPDATE t SET (a, b) = (1, 2), c = f(g, h) FROM u WHERE t.id = u.id"), "a b c");
        assert_eq!(of("SELECT a FROM t"), "");
    }

    #[test]
    fn a_name_is_reached_through_any_number_of_others() {
        let deps: BTreeMap<String, Names> = [("a", vec!["b"]), ("b", vec!["c"]), ("c", vec![]), ("d", vec!["d"])]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.into_iter().map(str::to_string).collect()))
            .collect();
        let of = |n: &str| reaching(&deps, &Names::from([n.to_string()])).into_iter().collect::<Vec<_>>().join("");
        assert_eq!((of("c").as_str(), of("a").as_str(), of("d").as_str()), ("abc", "a", "d"));
    }
}
