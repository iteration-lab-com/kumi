//! Schema migrations, the CLI side.
//!
//! `schema.sql` stays the one description of the database that every query is checked
//! against. Migrations are `migrations/NNNN_name.sql`, applied by number then filename by the server
//! when it starts (`kumi-rt/src/setup.rs`). The rule this file enforces on every
//! `kumi check`: running all migrations on an empty database gives exactly the schema in
//! `schema.sql`. Both sides are built in throwaway databases and compared by what the
//! database reports about itself, not by their text.
//!
//! The dialect seam is `Scratch`: a throwaway database that runs SQL the way the server
//! would and describes the result as a `Schema`. There is one for SQLite (in memory) and one
//! for PostgreSQL (a schema of its own in the server `pg.rs` finds or runs). Comparing two
//! `Schema`s and drafting a migration from the difference know one thing about the dialect:
//! whether it changes a table in place (`ALTER TABLE`, PostgreSQL) or by building it again
//! (SQLite).
use crate::diag::Diags;
use crate::spec::{App, Database};
use rusqlite::Connection;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

const DIR: &str = "migrations";
/// A checksum of everything the CLI and the runtime are built from. It is part of the key a
/// passing check is remembered under, so a pass does not outlive a change to the comparison,
/// to how a migration is run, or to the runtime's own tables.
const RULES: &str = crate::driver::BUILD;

// ---------------------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------------------

/// `(files in migration order, files that could not be read)`, or `None` without a `migrations/` folder.
#[allow(clippy::type_complexity)]
fn read(root: &Path) -> Option<(Vec<(String, String)>, Vec<(String, String)>)> {
    let entries = std::fs::read_dir(root.join(DIR)).ok()?;
    let mut names: Vec<String> = entries.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.ends_with(".sql")).collect();
    // Full filenames identify migrations. Parallel branches can pick the same
    // number, and padding may change as the history grows past 9999.
    names.sort_by(|a, b| number(a).cmp(&number(b)).then_with(|| a.cmp(b)));
    let (mut files, mut bad) = (Vec::new(), Vec::new());
    for name in names {
        match std::fs::read_to_string(root.join(DIR).join(&name)) {
            Ok(sql) => files.push((name, sql)),
            Err(e) => bad.push((name, e.to_string())),
        }
    }
    Some((files, bad))
}

/// The app's migrations as `(name, sql)`, in the order they are applied.
pub fn load(root: &Path) -> Vec<(String, String)> {
    read(root).map(|(files, _)| files).unwrap_or_default()
}

/// The number of a well-formed name: at least four digits, `_`, a lower-case name, `.sql`.
fn number(name: &str) -> Option<u64> {
    let (digits, rest) = name.strip_suffix(".sql")?.split_once('_')?;
    let word = !rest.is_empty() && rest.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if digits.len() >= 4 && digits.chars().all(|c| c.is_ascii_digit()) && word { digits.parse().ok() } else { None }
}

fn path(name: &str) -> String {
    format!("{DIR}/{name}")
}

/// Names, numbering and baseline marks: what can be judged without a database.
fn check_files(files: &[(String, String)], d: &mut Diags) {
    for (name, sql) in files {
        if number(name).is_none() {
            d.fix(
                "E201",
                &path(name),
                "a migration is named NNNN_name.sql: four or more digits, an underscore, a name in lower-case letters, digits and underscores",
                "rename the file, for example to 0002_add_tags.sql; `kumi migrate new <name>` picks the next number",
            );
        }
        let marks = sql.lines().filter(|l| l.contains("kumi:baseline")).count();
        let read = kumi_rt::setup::baselines(sql);
        if marks != read.len() || read.iter().any(|h| h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())) {
            d.fix(
                "E207",
                &path(name),
                "has a baseline mark the server would not read",
                "a mark is a line `-- kumi:baseline <64 hex digits>` in the comments at the top of the file, before any SQL; `kumi migrate baseline <old schema.sql>` writes one",
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// A small SQL reader: enough to split statements and to find the parts of a table
// definition the database does not report (CHECK constraints, a column's own text).
// ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum K {
    Word,
    Str,
    Quoted,
    Punct,
}

/// A token as a byte range of its source. Comments and whitespace are not tokens.
#[derive(Clone, Copy, Debug)]
struct Tok {
    k: K,
    a: usize,
    b: usize,
}

fn lex(s: &str) -> Vec<Tok> {
    let b = s.as_bytes();
    let (mut i, mut out) = (0, Vec::new());
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                i += 1;
            }
            i = (i + 2).min(b.len());
        } else if matches!(c, b'\'' | b'"' | b'`' | b'[') {
            let (a, close) = (i, if c == b'[' { b']' } else { c });
            let esc = c == b'\''
                && i > 0
                && matches!(b[i - 1], b'e' | b'E')
                && (i == 1 || !(b[i - 2].is_ascii_alphanumeric() || b[i - 2] == b'_' || b[i - 2] == b'$'));
            i += 1;
            while i < b.len() {
                if esc && b[i] == b'\\' {
                    let step = s[i + 1..].chars().next().map_or(0, char::len_utf8);
                    i += 1 + step;
                    continue;
                }
                if b[i] == close {
                    if close != b']' && b.get(i + 1) == Some(&close) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(Tok { k: if c == b'\'' { K::Str } else { K::Quoted }, a, b: i });
        } else if word(c) {
            let a = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            out.push(Tok { k: K::Word, a, b: i });
        } else {
            out.push(Tok { k: K::Punct, a: i, b: i + 1 });
            i += 1;
        }
    }
    out
}

fn is(s: &str, t: &Tok, word: &str) -> bool {
    t.k == K::Word && s[t.a..t.b].eq_ignore_ascii_case(word)
}

fn punct(s: &str, t: &Tok, c: &str) -> bool {
    t.k == K::Punct && &s[t.a..t.b] == c
}

/// The name a word or quoted token stands for.
fn ident(s: &str, t: &Tok) -> String {
    let raw = &s[t.a..t.b];
    match t.k {
        K::Quoted if raw.len() >= 2 => {
            let q = &raw[..1];
            let inner = &raw[1..raw.len() - 1];
            if q == "[" { inner.to_string() } else { inner.replace(&format!("{q}{q}"), q) }
        }
        _ => raw.to_string(),
    }
}

/// The source text of some tokens on one line, without comments.
fn join(s: &str, toks: &[Tok]) -> String {
    let mut o = String::new();
    for (i, t) in toks.iter().enumerate() {
        if i > 0 && toks[i - 1].b < t.a {
            o.push(' ');
        }
        o.push_str(&s[t.a..t.b]);
    }
    o
}

/// A form in which two spellings of the same SQL are equal: case, quoting of names,
/// whitespace and comments do not count. String literals are kept as written.
fn norm_toks(s: &str, toks: &[Tok]) -> String {
    let parts: Vec<String> = toks
        .iter()
        .map(|t| match t.k {
            K::Word => s[t.a..t.b].to_ascii_uppercase(),
            K::Quoted => ident(s, t).to_ascii_uppercase(),
            _ => s[t.a..t.b].to_string(),
        })
        .collect();
    parts.join(" ")
}

fn norm(s: &str) -> String {
    norm_toks(s, &lex(s))
}

/// Split SQL into statements. A trigger's body holds semicolons of its own.
fn statements(sql: &str) -> Vec<&str> {
    let toks = lex(sql);
    let mut out = Vec::new();
    let (mut start, mut trigger, mut body, mut done, mut cases) = (None, false, false, false, 0u32);
    for (i, t) in toks.iter().enumerate() {
        let semi = punct(sql, t, ";");
        let Some(st) = start else {
            if !semi {
                start = Some(i);
                let rest = &toks[i..];
                let skip = if rest.len() > 1 && (is(sql, &rest[1], "TEMP") || is(sql, &rest[1], "TEMPORARY")) { 2 } else { 1 };
                trigger = is(sql, t, "CREATE") && rest.get(skip).is_some_and(|x| is(sql, x, "TRIGGER"));
                (body, done, cases) = (false, false, 0);
            }
            continue;
        };
        if trigger {
            if is(sql, t, "BEGIN") {
                body = true;
            } else if is(sql, t, "CASE") {
                cases += 1;
            } else if is(sql, t, "END") {
                if cases > 0 {
                    cases -= 1;
                } else {
                    done = true;
                }
            }
        }
        if semi && (!trigger || !body || done) {
            out.push(&sql[toks[st].a..toks[i - 1].b]);
            start = None;
        }
    }
    if let (Some(st), Some(last)) = (start, toks.last()) {
        out.push(&sql[toks[st].a..last.b]);
    }
    out
}

/// What a `CREATE TABLE` statement says that the database does not report on request.
#[derive(Default)]
struct TableText {
    /// `(column name, its definition as written, COLLATE name)`.
    cols: Vec<(String, String, Option<String>)>,
    checks: Vec<String>,
    autoincrement: bool,
}

/// The token range between the outermost parentheses of a `CREATE TABLE`, exclusive.
fn table_body(sql: &str, toks: &[Tok]) -> Option<(usize, usize)> {
    let open = toks.iter().position(|t| punct(sql, t, "("))?;
    let mut depth = 0;
    for (i, t) in toks.iter().enumerate().skip(open) {
        if punct(sql, t, "(") {
            depth += 1;
        } else if punct(sql, t, ")") {
            depth -= 1;
            if depth == 0 {
                return Some((open + 1, i));
            }
        }
    }
    None
}

fn table_text(sql: &str) -> TableText {
    let toks = lex(sql);
    let mut out = TableText::default();
    let Some((a, b)) = table_body(sql, &toks) else { return out };
    let mut segments: Vec<&[Tok]> = Vec::new();
    let (mut depth, mut from) = (0, a);
    for i in a..b {
        if punct(sql, &toks[i], "(") {
            depth += 1;
        } else if punct(sql, &toks[i], ")") {
            depth -= 1;
        } else if depth == 0 && punct(sql, &toks[i], ",") {
            segments.push(&toks[from..i]);
            from = i + 1;
        }
    }
    segments.push(&toks[from..b]);
    for seg in segments {
        let Some(first) = seg.first() else { continue };
        for (i, t) in seg.iter().enumerate() {
            if is(sql, t, "AUTOINCREMENT") {
                out.autoincrement = true;
            }
            if is(sql, t, "CHECK") && seg.get(i + 1).is_some_and(|n| punct(sql, n, "(")) {
                let mut depth = 0;
                for (j, n) in seg.iter().enumerate().skip(i + 1) {
                    if punct(sql, n, "(") {
                        depth += 1;
                    } else if punct(sql, n, ")") {
                        depth -= 1;
                        if depth == 0 {
                            out.checks.push(join(sql, &seg[i..=j]));
                            break;
                        }
                    }
                }
            }
        }
        let constraint = ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"].iter().any(|w| is(sql, first, w));
        if !constraint && first.k != K::Str && first.k != K::Punct {
            let collate = seg.iter().position(|t| is(sql, t, "COLLATE")).and_then(|i| seg.get(i + 1)).map(|t| ident(sql, t).to_ascii_uppercase());
            out.cols.push((ident(sql, first), join(sql, seg), collate));
        }
    }
    out
}

/// The columns a `CREATE TABLE` statement defines, in order: the name in lower case and the
/// definition as written. For what a component expects of a table of the app.
pub(crate) fn table_columns(sql: &str) -> Vec<(String, String)> {
    table_text(sql).cols.into_iter().map(|(name, def, _)| (name.to_ascii_lowercase(), def)).collect()
}

/// A `CREATE TABLE` statement with the table's name replaced.
fn renamed(sql: &str, to: &str) -> String {
    let toks = lex(sql);
    match toks.iter().position(|t| punct(sql, t, "(")) {
        Some(open) if open > 0 => format!("{}{to}{}", &sql[..toks[open - 1].a], &sql[toks[open - 1].b..]),
        _ => sql.to_string(),
    }
}

// ---------------------------------------------------------------------------------------
// What a database's schema is, in terms every dialect has
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Col {
    name: String,
    /// The declared type, as written.
    ty: String,
    notnull: bool,
    default: Option<String>,
    /// The definition as written, when the dialect keeps it: what `ADD COLUMN` takes.
    def: Option<String>,
    /// Anything else that must agree (collation, a generated column's expression):
    /// `(as shown, as compared)`.
    extra: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
struct Table {
    name: String,
    /// The statement that creates it.
    sql: String,
    cols: Vec<Col>,
    pk: Vec<String>,
    /// Each as `(a, b) REFERENCES t (x, y) ON DELETE CASCADE`.
    fks: Vec<String>,
    /// CHECK constraints: `(as written, normalized)`.
    checks: Vec<(String, String)>,
    /// UNIQUE constraints written inside the table, each as `(a, b)`.
    uniques: Vec<String>,
    /// Storage options that change behaviour (`WITHOUT ROWID`, `STRICT`, `AUTOINCREMENT`).
    options: Vec<&'static str>,
    /// The database changes nullability, defaults and constraints of a table where it stands
    /// (PostgreSQL), so a difference is settled by an `ALTER TABLE` instead of a rebuild.
    in_place: bool,
    /// Where constraints have names: `(what, name)`, with `what` as `constraint_key` gives it.
    names: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
struct Index {
    name: String,
    table: String,
    unique: bool,
    /// Each as `col`, `col DESC` or `col COLLATE X`.
    cols: Vec<String>,
    /// For a partial or expression index, its normalized text: compared as a whole.
    detail: Option<String>,
    sql: String,
}

#[derive(Debug, Clone, Default)]
struct Other {
    name: String,
    table: String,
    sql: String,
}

#[derive(Debug, Clone, Default)]
struct Schema {
    /// In the order they were created.
    tables: Vec<Table>,
    indexes: Vec<Index>,
    views: Vec<Other>,
    triggers: Vec<Other>,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

impl Schema {
    fn table(&self, name: &str) -> Option<&Table> {
        self.tables.iter().find(|t| same(&t.name, name))
    }
    fn index(&self, name: &str) -> Option<&Index> {
        self.indexes.iter().find(|t| same(&t.name, name))
    }
}

impl Table {
    fn col(&self, name: &str) -> Option<&Col> {
        self.cols.iter().find(|c| same(&c.name, name))
    }
    /// `ALTER TABLE t DROP CONSTRAINT name;` for the constraint filed under `what`.
    fn drop_constraint(&self, what: &str) -> Option<String> {
        let name = &self.names.iter().find(|(k, _)| k == what)?.1;
        Some(format!("ALTER TABLE {} DROP CONSTRAINT {name};", self.name))
    }
}

impl Index {
    fn describe(&self) -> String {
        match &self.detail {
            Some(_) => format!("`{}`", join(&self.sql, &lex(&self.sql))),
            None => format!("{}on {} ({})", if self.unique { "unique, " } else { "" }, self.table, self.cols.join(", ")),
        }
    }
}

/// Why a statement did not run.
struct Fail {
    /// The statement's number in its file and how it begins.
    at: Option<(usize, String)>,
    msg: String,
    fix: Option<String>,
}

/// A throwaway database in the app's dialect.
trait Scratch {
    /// Run a file's SQL. `as_migration` applies the rules the server's start imposes on a
    /// migration (one transaction, the app's own tables only) and checks what it leaves behind.
    fn run(&mut self, sql: &str, as_migration: bool) -> Result<(), Fail>;
    fn schema(&self) -> Result<Schema, String>;
    /// Rows in a table, to notice migrations that insert into an empty database.
    fn rows(&self, table: &str) -> i64;
    /// Try a migration on a database that holds rows: load `rows` into the database as it
    /// stands, run `sql` on top as a migration, and undo both. `None` when the rows do not fit
    /// the database as it stands, so nothing can be said; otherwise how the migration fared.
    fn rehearse(&mut self, rows: &str, sql: &str) -> Option<Result<(), Fail>>;
}

/// A new, empty one. The error says why there is none and what to do about it.
fn scratch(db: Database) -> Result<Box<dyn Scratch>, Problem> {
    match db {
        Database::Sqlite => SqliteScratch::new().map(|s| Box::new(s) as Box<dyn Scratch>).map_err(|msg| Problem {
            file: format!("{DIR}/"),
            msg,
            fix: "report this: the checker could not use its scratch database".to_string(),
        }),
        Database::Postgres => PgScratch::new().map(|s| Box::new(s) as Box<dyn Scratch>),
    }
}

// ---------------------------------------------------------------------------------------
// SQLite
// ---------------------------------------------------------------------------------------

#[derive(Default)]
struct Guard {
    on: bool,
    denied: Option<(String, String)>,
}

struct SqliteScratch {
    conn: Connection,
    guard: Arc<Mutex<Guard>>,
}

/// Pragmas a migration may use: they read, or last only for the transaction.
const PRAGMAS: &[&str] = &[
    "defer_foreign_keys",
    "foreign_key_check",
    "foreign_key_list",
    "index_info",
    "index_list",
    "index_xinfo",
    "integrity_check",
    "quick_check",
    "table_info",
    "table_list",
    "table_xinfo",
];

impl SqliteScratch {
    fn new() -> Result<SqliteScratch, String> {
        let e = |e: rusqlite::Error| e.to_string();
        let mut conn = Connection::open_in_memory().map_err(e)?;
        // Off, as it is while the server applies a migration (see `apply` in the runtime's setup.rs).
        conn.execute_batch("PRAGMA foreign_keys=OFF;").map_err(e)?;
        conn.execute_batch(&kumi_rt::sysschema::system_schema(kumi_rt::db::Dialect::Sqlite)).map_err(e)?;
        let guard: Arc<Mutex<Guard>> = Arc::default();
        let g = guard.clone();
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            let mut g = g.lock().unwrap();
            if !g.on {
                return Authorization::Allow;
            }
            let runtime = |t: &str| {
                t.starts_with("kumi_").then(|| {
                    (
                        format!("changes the definition of `{t}`, which belongs to the runtime"),
                        "a migration may change rows in kumi_ tables, never their definition".to_string(),
                    )
                })
            };
            let denied = match ctx.action {
                AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => Some((
                    "BEGIN, COMMIT and ROLLBACK are not allowed in a migration".to_string(),
                    "remove them: the server runs each migration file inside one transaction and rolls it back if a statement fails".to_string(),
                )),
                AuthAction::Attach { .. } | AuthAction::Detach { .. } => {
                    Some(("ATTACH and DETACH are not allowed in a migration".to_string(), "a migration changes the app's own database only".to_string()))
                }
                AuthAction::Pragma { pragma_name, .. } if pragma_name.eq_ignore_ascii_case("foreign_keys") => Some((
                    "PRAGMA foreign_keys has no effect inside a migration".to_string(),
                    "remove it: on SQLite a migration already runs with foreign keys unenforced, and the whole database is checked for broken references before it commits".to_string(),
                )),
                AuthAction::Pragma { pragma_name, .. } if !PRAGMAS.contains(&pragma_name.to_ascii_lowercase().as_str()) => Some((
                    format!("PRAGMA {pragma_name} is not allowed in a migration"),
                    format!("a migration changes tables and rows, not settings; allowed pragmas: {}", PRAGMAS.join(", ")),
                )),
                AuthAction::CreateTable { table_name }
                | AuthAction::DropTable { table_name }
                | AuthAction::AlterTable { table_name, .. }
                | AuthAction::CreateIndex { table_name, .. }
                | AuthAction::DropIndex { table_name, .. }
                | AuthAction::CreateTrigger { table_name, .. }
                | AuthAction::DropTrigger { table_name, .. } => runtime(table_name),
                _ => None,
            };
            match denied {
                Some(why) => {
                    g.denied = Some(why);
                    Authorization::Deny
                }
                None => Authorization::Allow,
            }
        }))
        .map_err(e)?;
        Ok(SqliteScratch { conn, guard })
    }

    fn open_file(path: &Path) -> Result<SqliteScratch, String> {
        let e = |e: rusqlite::Error| e.to_string();
        let conn = Connection::open(path).map_err(e)?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(e)?;
        Ok(SqliteScratch { conn, guard: Arc::default() })
    }

    fn list<T>(&self, sql: &str, f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>) -> Result<Vec<T>, String> {
        let mut st = self.conn.prepare(sql).map_err(|e| e.to_string())?;
        let rows = st.query_map([], f).map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<T>, _>>().map_err(|e| e.to_string())
    }
}

/// Names the comparison leaves out: SQLite's own and the runtime's.
fn internal(name: &str) -> bool {
    name.starts_with("sqlite_") || name.starts_with("kumi_")
}

impl SqliteScratch {
    /// Run each statement of `sql`, under the rules for a migration when `as_migration`.
    fn each(&mut self, sql: &str, as_migration: bool) -> Result<(), Fail> {
        *self.guard.lock().unwrap() = Guard { on: as_migration, denied: None };
        let mut result = Ok(());
        for (n, text) in statements(sql).into_iter().enumerate() {
            let step = self.conn.prepare(text).and_then(|mut st| {
                let mut rows = st.raw_query();
                while rows.next()?.is_some() {}
                Ok(())
            });
            if let Err(e) = step {
                let start: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(70).collect();
                let at = Some((n + 1, start));
                result = Err(match self.guard.lock().unwrap().denied.take() {
                    Some((msg, fix)) => Fail { at, msg, fix: Some(fix) },
                    // The database's message repeats the whole statement; it is named already.
                    None => Fail { at, msg: e.to_string().replace(&format!(" in {text}"), "").replace('\n', " "), fix: None },
                });
                break;
            }
        }
        self.guard.lock().unwrap().on = false;
        result
    }
    fn check_foreign_keys(&self, on_empty: bool) -> Result<(), Fail> {
        let broken =
            self.list("PRAGMA foreign_key_check", |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(2)?))).map_err(|msg| Fail { at: None, msg, fix: None })?;
        if let Some((child, parent)) = broken.first() {
            let where_at = if on_empty { "on an empty database it " } else { "it " };
            let fix = if on_empty { "insert the row it refers to first, or leave the row out" } else { "update or delete the rows that refer to it first" };
            return Err(Fail {
                at: None,
                msg: format!("{where_at}leaves a row in `{child}` that points at a row of `{parent}` which does not exist"),
                fix: Some(fix.to_string()),
            });
        }
        Ok(())
    }
}

impl Scratch for SqliteScratch {
    fn rehearse(&mut self, rows: &str, sql: &str) -> Option<Result<(), Fail>> {
        // Inside a savepoint: SQLite undoes changes to tables and to their definitions alike.
        self.conn.execute_batch("SAVEPOINT kumi_rehearse").ok()?;
        let fared = match self.conn.execute_batch(rows) {
            Err(_) => None,
            Ok(()) => {
                // Only rehearse when the seed rows themselves satisfy foreign keys at this stage.
                if self.check_foreign_keys(false).is_err() { None } else { Some(self.each(sql, true).and_then(|()| self.check_foreign_keys(false))) }
            }
        };
        let _ = self.conn.execute_batch("ROLLBACK TO kumi_rehearse; RELEASE kumi_rehearse");
        fared
    }

    fn run(&mut self, sql: &str, as_migration: bool) -> Result<(), Fail> {
        self.each(sql, as_migration)?;
        if as_migration {
            self.check_foreign_keys(true)?;
        }
        Ok(())
    }

    fn rows(&self, table: &str) -> i64 {
        self.conn.query_row(&format!("SELECT COUNT(*) FROM \"{}\"", table.replace('"', "\"\"")), [], |r| r.get(0)).unwrap_or(0)
    }

    fn schema(&self) -> Result<Schema, String> {
        let mut s = Schema::default();
        let master = self.list("SELECT type, name, tbl_name, COALESCE(sql, '') FROM sqlite_master ORDER BY rowid", |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })?;
        let mut texts = Vec::new();
        for (kind, name, table, sql) in master {
            if internal(&name) || internal(&table) {
                continue;
            }
            match kind.as_str() {
                "table" => {
                    texts.push(table_text(&sql));
                    s.tables.push(Table { name, sql, ..Table::default() });
                }
                "index" => s.indexes.push(Index { name, table, sql, ..Index::default() }),
                "view" => s.views.push(Other { name, table, sql }),
                "trigger" => s.triggers.push(Other { name, table, sql }),
                _ => {}
            }
        }
        // Columns. `hidden` is 2 or 3 for a generated column.
        let cols = self.list(
            "SELECT m.name, p.name, p.type, p.\"notnull\", p.dflt_value, p.pk, p.hidden FROM sqlite_master m JOIN pragma_table_xinfo(m.name) p WHERE m.type = 'table' ORDER BY m.rowid, p.cid",
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            },
        )?;
        let mut pks: Vec<(usize, i64, String)> = Vec::new();
        for (table, name, ty, notnull, default, pk, hidden) in cols {
            let Some(ti) = s.tables.iter().position(|t| t.name == table) else { continue };
            let written = texts[ti].cols.iter().find(|(n, _, _)| same(n, &name));
            let mut extra = Vec::new();
            if let Some(coll) = written.and_then(|(_, _, c)| c.as_ref()).filter(|c| *c != "BINARY") {
                extra.push((format!("COLLATE {coll}"), coll.clone()));
            }
            if hidden >= 2 {
                extra.push(match written {
                    Some((_, def, _)) => (format!("generated as `{def}`"), norm(def)),
                    None => ("generated".to_string(), String::new()),
                });
            }
            if pk > 0 {
                pks.push((ti, pk, name.clone()));
            }
            s.tables[ti].cols.push(Col { name, ty, notnull: notnull != 0, default, def: written.map(|(_, def, _)| def.clone()), extra });
        }
        pks.sort();
        for (ti, _, name) in pks {
            s.tables[ti].pk.push(name);
        }
        for (ti, text) in texts.iter().enumerate() {
            s.tables[ti].checks = text.checks.iter().map(|c| (c.clone(), norm(c))).collect();
            s.tables[ti].checks.sort_by(|a, b| a.1.cmp(&b.1));
            if text.autoincrement {
                s.tables[ti].options.push("AUTOINCREMENT");
            }
        }
        for (name, without_rowid, strict) in self.list("SELECT name, wr, strict FROM pragma_table_list WHERE schema = 'main'", |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })? {
            if let Some(t) = s.tables.iter_mut().find(|t| t.name == name) {
                if without_rowid != 0 {
                    t.options.push("WITHOUT ROWID");
                }
                if strict != 0 {
                    t.options.push("STRICT");
                }
            }
        }
        // Foreign keys, one row per column pair.
        let fks = self.list(
            "SELECT m.name, f.id, f.\"table\", f.\"from\", f.\"to\", f.on_update, f.on_delete FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) f WHERE m.type = 'table' ORDER BY m.rowid, f.id, f.seq",
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )?;
        // The columns of one foreign key as the database lists them, named where they are taken apart.
        #[allow(clippy::type_complexity)]
        let mut grouped: Vec<(String, i64, String, Vec<String>, Vec<String>, String, String)> = Vec::new();
        for (table, id, parent, from, to, on_update, on_delete) in fks {
            match grouped.last_mut() {
                Some(g) if g.0 == table && g.1 == id => {
                    g.3.push(from);
                    g.4.extend(to);
                }
                _ => grouped.push((table, id, parent, vec![from], to.into_iter().collect(), on_update, on_delete)),
            }
        }
        for (table, _, parent, from, mut to, on_update, on_delete) in grouped {
            if to.is_empty() {
                // `REFERENCES parent` means the parent's primary key.
                to = s.table(&parent).map(|p| p.pk.clone()).unwrap_or_default();
            }
            let mut text = format!("({}) REFERENCES {parent} ({})", from.join(", "), to.join(", "));
            if on_update != "NO ACTION" {
                text.push_str(&format!(" ON UPDATE {on_update}"));
            }
            if on_delete != "NO ACTION" {
                text.push_str(&format!(" ON DELETE {on_delete}"));
            }
            if let Some(t) = s.tables.iter_mut().find(|t| t.name == table) {
                t.fks.push(text);
                t.fks.sort();
            }
        }
        // Indexes: `origin` is c for CREATE INDEX, u for a UNIQUE constraint, pk for a primary key.
        let listed = self.list(
            "SELECT m.name, i.name, i.\"unique\", i.origin, i.partial FROM sqlite_master m JOIN pragma_index_list(m.name) i WHERE m.type = 'table' ORDER BY m.rowid, i.seq",
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?)),
        )?;
        let keys = self.list(
            "SELECT i.name, x.name, x.\"desc\", x.coll FROM sqlite_master m JOIN pragma_index_list(m.name) i JOIN pragma_index_xinfo(i.name) x WHERE m.type = 'table' AND x.key = 1 ORDER BY i.name, x.seqno",
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<String>>(3)?)),
        )?;
        for (table, name, unique, origin, partial) in listed {
            let mut expression = false;
            let cols: Vec<String> = keys
                .iter()
                .filter(|k| k.0 == name)
                .map(|(_, col, desc, coll)| {
                    expression |= col.is_none();
                    let mut c = col.clone().unwrap_or_else(|| "<expression>".to_string());
                    if *desc != 0 {
                        c.push_str(" DESC");
                    }
                    if let Some(coll) = coll.as_ref().filter(|c| *c != "BINARY") {
                        c.push_str(&format!(" COLLATE {coll}"));
                    }
                    c
                })
                .collect();
            if origin == "u" {
                if let Some(t) = s.tables.iter_mut().find(|t| t.name == table) {
                    t.uniques.push(format!("({})", cols.join(", ")));
                    t.uniques.sort();
                }
            } else if let Some(ix) = s.indexes.iter_mut().find(|ix| ix.name == name) {
                ix.unique = unique != 0;
                ix.cols = cols;
                if partial != 0 || expression {
                    let toks = lex(&ix.sql);
                    let on = toks.iter().position(|t| is(&ix.sql, t, "ON")).unwrap_or(0);
                    ix.detail = Some(norm_toks(&ix.sql, &toks[on..]));
                }
            }
        }
        Ok(s)
    }
}

// ---------------------------------------------------------------------------------------
// PostgreSQL
// ---------------------------------------------------------------------------------------

/// A schema of its own in the server `pg.rs` finds or runs, dropped with this value.
/// PostgreSQL keeps no statement text, so the description comes from the catalogs, and what
/// SQLite compares as text (CHECK constraints, index definitions, views, triggers) is compared
/// in the form PostgreSQL prints it back, which is the same for two spellings of one thing.
struct PgScratch {
    conn: std::cell::RefCell<kumi_rt::postgres::PgConn>,
    schema: String,
}

/// The runtime's tables, whose definition a migration may not change.
const RUNTIME_TABLES: &[&str] = &["kumi_meta", "kumi_outbox", "kumi_jobs", "kumi_schedules", "kumi_calls", "kumi_migrations"];

/// One piece of PostgreSQL SQL: a word (keyword or name, lower-cased unless it was quoted),
/// or one other character. Strings, dollar-quoted bodies and comments are skipped.
#[derive(Debug, PartialEq)]
enum PgTok {
    Word(String),
    Punct(u8),
}

/// The tokens of `sql` with the byte offset where each starts.
fn pg_lex(sql: &str) -> Vec<(usize, PgTok)> {
    let b = sql.as_bytes();
    let (mut i, mut out) = (0, Vec::new());
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            // Block comments nest.
            let mut depth = 1;
            i += 2;
            while i < b.len() && depth > 0 {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else if c == b'\'' {
            // `E'...'` strings escape with a backslash; the E was read as a word just before.
            let escapes = i > 0 && matches!(b[i - 1], b'e' | b'E') && (i < 2 || !word(b[i - 2]));
            i += 1;
            while i < b.len() {
                if escapes && b[i] == b'\\' {
                    i += 2;
                } else if b[i] == b'\'' {
                    i += 1;
                    if b.get(i) != Some(&b'\'') {
                        break;
                    }
                    i += 1;
                } else {
                    i += 1;
                }
            }
        } else if c == b'"' {
            let at = i;
            i += 1;
            let mut name = String::new();
            while i < b.len() {
                if b[i] == b'"' {
                    i += 1;
                    if b.get(i) != Some(&b'"') {
                        break;
                    }
                }
                name.push(b[i] as char);
                i += 1;
            }
            out.push((at, PgTok::Word(name)));
        } else if c == b'$' && (i == 0 || !word(b[i - 1])) {
            // `$tag$ ... $tag$`: skipped as a whole. `$1` is a parameter.
            let tag_end = (i + 1..b.len()).find(|&k| !(word(b[k]))).filter(|&k| b[k] == b'$' && !b[i + 1].is_ascii_digit());
            match tag_end {
                Some(k) => {
                    let tag = &sql[i..=k];
                    i = sql[k + 1..].find(tag).map_or(b.len(), |at| k + 1 + at + tag.len());
                }
                None => {
                    out.push((i, PgTok::Punct(c)));
                    i += 1;
                }
            }
        } else if word(c) {
            let at = i;
            while i < b.len() && (word(b[i]) || b[i] == b'$') {
                i += 1;
            }
            out.push((at, PgTok::Word(sql[at..i].to_ascii_lowercase())));
        } else {
            out.push((i, PgTok::Punct(c)));
            i += 1;
        }
    }
    out
}

/// Split SQL into statements at the semicolons that end one. A function written with
/// `BEGIN ATOMIC ... END` holds semicolons of its own.
pub(crate) fn pg_statements(sql: &str) -> Vec<&str> {
    let toks = pg_lex(sql);
    let is = |t: &PgTok, w: &str| matches!(t, PgTok::Word(x) if x == w);
    let (mut out, mut start, mut atomic, mut cases) = (Vec::new(), None, false, 0u32);
    for (i, (at, t)) in toks.iter().enumerate() {
        if start.is_none() {
            if *t == PgTok::Punct(b';') {
                continue;
            }
            (start, atomic, cases) = (Some(*at), false, 0);
        }
        if is(t, "atomic") && i > 0 && is(&toks[i - 1].1, "begin") {
            atomic = true;
        } else if atomic && is(t, "case") {
            cases += 1;
        } else if atomic && is(t, "end") {
            if cases > 0 {
                cases -= 1;
            } else {
                atomic = false;
            }
        }
        if *t == PgTok::Punct(b';') && !atomic {
            out.extend(start.take().map(|st| sql[st..*at].trim_end()));
        }
    }
    out.extend(start.map(|st| sql[st..].trim_end()));
    out
}

/// What a migration may not contain on PostgreSQL: `(what is wrong, what to do)`.
fn pg_denied(stmt: &str) -> Option<(String, String)> {
    let words: Vec<String> = pg_lex(stmt).into_iter().filter_map(|(_, t)| if let PgTok::Word(w) = t { Some(w) } else { None }).collect();
    let first = words.first()?.as_str();
    let second = words.get(1).map(String::as_str).unwrap_or("");
    match first {
        "begin" | "start" | "commit" | "end" | "rollback" | "abort" | "savepoint" | "release" => Some((
            "BEGIN, COMMIT and ROLLBACK are not allowed in a migration".to_string(),
            "remove them: the server runs each migration file inside one transaction and rolls it back if a statement fails".to_string(),
        )),
        "prepare" if second == "transaction" => Some((
            "PREPARE TRANSACTION is not allowed in a migration".to_string(),
            "remove it: the server runs each migration file inside one transaction of its own".to_string(),
        )),
        "set" if !matches!(second, "local" | "constraints") => Some((
            format!("SET {} changes a setting for the whole session, which is not allowed in a migration", second.to_ascii_uppercase()),
            "a migration changes tables and rows, not settings; SET LOCAL lasts for the migration only and is allowed".to_string(),
        )),
        "reset" => Some((
            "RESET changes a setting for the whole session, which is not allowed in a migration".to_string(),
            "a migration changes tables and rows, not settings".to_string(),
        )),
        "alter" | "drop" | "create" | "comment" => words.iter().find(|w| RUNTIME_TABLES.contains(&w.as_str())).map(|t| {
            (
                format!("changes the definition of `{t}`, which belongs to the runtime"),
                "a migration may change rows in kumi_ tables, never their definition".to_string(),
            )
        }),
        _ => None,
    }
}

/// A server error as a migration message: without the SQLSTATE in front, on one line.
fn pg_msg(e: &kumi_rt::db::DbError) -> String {
    let text = match kumi_rt::postgres::sqlstate(e) {
        Some(_) => &e.0[16..],
        None => e.0.as_str(),
    };
    crate::pg::with_reason(text.lines().map(str::trim).collect::<Vec<_>>().join("; "), e)
}

impl PgScratch {
    fn new() -> Result<PgScratch, Problem> {
        let (conn, schema) = crate::pg::scratch().map_err(|p| Problem { file: "kumi.toml".to_string(), msg: p.msg, fix: p.fix })?;
        Ok(PgScratch { conn: std::cell::RefCell::new(conn), schema })
    }

    fn list(&self, sql: &str) -> Result<Vec<Vec<kumi_rt::db::Val>>, String> {
        use kumi_rt::db::Conn;
        self.conn.borrow_mut().query(sql, &[self.schema.as_str().into()]).map_err(|e| pg_msg(&e))
    }

    /// What PostgreSQL printed, without the scratch schema's name in front of the app's tables.
    fn plain(&self, text: &str) -> String {
        text.replace(&format!("{}.", self.schema), "")
    }
}

impl Drop for PgScratch {
    fn drop(&mut self) {
        use kumi_rt::db::Conn;
        let c = self.conn.get_mut();
        let _ = c.rollback();
        let _ = c.batch(&format!("ROLLBACK; DROP SCHEMA IF EXISTS \"{}\" CASCADE", self.schema));
    }
}

fn pg_text(row: &[kumi_rt::db::Val], i: usize) -> String {
    match row.get(i) {
        Some(kumi_rt::db::Val::Text(s)) => s.clone(),
        Some(kumi_rt::db::Val::Int(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn pg_opt(row: &[kumi_rt::db::Val], i: usize) -> Option<String> {
    match row.get(i) {
        Some(kumi_rt::db::Val::Text(s)) => Some(s.clone()),
        _ => None,
    }
}

fn pg_flag(row: &[kumi_rt::db::Val], i: usize) -> bool {
    matches!(row.get(i), Some(kumi_rt::db::Val::Int(n)) if *n != 0)
}

/// `ON UPDATE` / `ON DELETE` as pg_constraint stores it.
fn pg_action(code: &str) -> Option<&'static str> {
    match code {
        "r" => Some("RESTRICT"),
        "c" => Some("CASCADE"),
        "n" => Some("SET NULL"),
        "d" => Some("SET DEFAULT"),
        _ => None,
    }
}

impl Scratch for PgScratch {
    fn rehearse(&mut self, rows: &str, sql: &str) -> Option<Result<(), Fail>> {
        use kumi_rt::db::Conn;
        let stmts = pg_statements(sql);
        // What a migration may not hold is reported by the real run.
        if stmts.iter().any(|text| pg_denied(text).is_some()) {
            return None;
        }
        let c = self.conn.get_mut();
        c.batch("BEGIN").ok()?;
        let fared = match c.batch(rows) {
            Err(_) => None,
            Ok(()) => {
                let mut fared = Ok(());
                for (n, text) in stmts.iter().enumerate() {
                    if let Err(e) = c.batch(text) {
                        let begins: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(70).collect();
                        fared = Err(Fail { at: Some((n + 1, begins)), msg: pg_msg(&e), fix: None });
                        break;
                    }
                }
                // Constraints that are checked late speak up at commit: ask them now.
                if fared.is_ok()
                    && let Err(e) = c.batch("SET CONSTRAINTS ALL IMMEDIATE")
                {
                    fared = Err(Fail { at: None, msg: pg_msg(&e), fix: None });
                }
                Some(fared)
            }
        };
        let _ = c.batch("ROLLBACK");
        fared
    }

    fn run(&mut self, sql: &str, as_migration: bool) -> Result<(), Fail> {
        use kumi_rt::db::Conn;
        let stmts = pg_statements(sql);
        let begins = |text: &str| -> String { text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(70).collect() };
        if as_migration {
            for (n, text) in stmts.iter().enumerate() {
                if let Some((msg, fix)) = pg_denied(text) {
                    return Err(Fail { at: Some((n + 1, begins(text))), msg, fix: Some(fix) });
                }
            }
        }
        let c = self.conn.get_mut();
        // As at a server's start: one transaction around the whole file.
        if as_migration {
            c.batch("BEGIN").map_err(|e| Fail { at: None, msg: pg_msg(&e), fix: None })?;
        }
        for (n, text) in stmts.iter().enumerate() {
            if let Err(e) = c.batch(text) {
                if as_migration {
                    let _ = c.batch("ROLLBACK");
                }
                return Err(Fail { at: Some((n + 1, begins(text))), msg: pg_msg(&e), fix: None });
            }
        }
        if as_migration {
            // Constraints that are checked late (deferred ones) speak up here.
            if let Err(e) = c.batch("COMMIT") {
                let _ = c.batch("ROLLBACK");
                return Err(Fail { at: None, msg: format!("on an empty database it does not commit: {}", pg_msg(&e)), fix: None });
            }
        }
        Ok(())
    }

    fn rows(&self, table: &str) -> i64 {
        use kumi_rt::db::{Conn, Val};
        let found = self.conn.borrow_mut().query(&format!("SELECT COUNT(*) FROM \"{}\"", table.replace('"', "\"\"")), &[]);
        match found.ok().and_then(|r| r.first().and_then(|r| r.first().cloned())) {
            Some(Val::Int(n)) => n,
            _ => 0,
        }
    }

    fn schema(&self) -> Result<Schema, String> {
        const NS: &str = "(SELECT oid FROM pg_namespace WHERE nspname = ?1)";
        let mut s = Schema::default();
        let mut oids: Vec<String> = Vec::new();
        for r in self.list(&format!("SELECT c.oid, c.relname::text FROM pg_class c WHERE c.relnamespace = {NS} AND c.relkind IN ('r', 'p') ORDER BY c.oid"))? {
            let name = pg_text(&r, 1);
            if !internal(&name) {
                oids.push(pg_text(&r, 0));
                s.tables.push(Table { name, in_place: true, ..Table::default() });
            }
        }
        let table_of = |oid: &str| oids.iter().position(|o| o == oid);
        // Columns. A serial column is an integer whose default draws from a sequence it owns.
        let cols = self.list(&format!(
            "SELECT a.attrelid, a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, pg_get_expr(d.adbin, d.adrelid), a.attidentity::text, a.attgenerated::text, \
             CASE WHEN a.attcollation <> t.typcollation THEN (SELECT l.collname::text FROM pg_collation l WHERE l.oid = a.attcollation) END, \
             a.attidentity = '' AND pg_get_serial_sequence(c.oid::regclass::text, a.attname) IS NOT NULL \
             FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_type t ON t.oid = a.atttypid \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE c.relnamespace = {NS} AND c.relkind IN ('r', 'p') AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attrelid, a.attnum"
        ))?;
        for r in &cols {
            let Some(ti) = table_of(&pg_text(r, 0)) else { continue };
            let (name, ty, notnull) = (pg_text(r, 1), pg_text(r, 2), pg_flag(r, 3));
            let (expr, identity, generated, collation, serial) = (pg_opt(r, 4), pg_text(r, 5), pg_text(r, 6), pg_opt(r, 7), pg_flag(r, 8));
            let mut extra = Vec::new();
            let mut def = format!("{name} {ty}");
            if let Some(coll) = &collation {
                extra.push((format!("COLLATE \"{coll}\""), coll.clone()));
                def.push_str(&format!(" COLLATE \"{coll}\""));
            }
            let mut default = None;
            match (identity.as_str(), generated.as_str()) {
                ("a" | "d", _) => {
                    let how = if identity == "a" { "ALWAYS" } else { "BY DEFAULT" };
                    extra.push((format!("GENERATED {how} AS IDENTITY"), format!("IDENTITY {how}")));
                    def.push_str(&format!(" GENERATED {how} AS IDENTITY"));
                }
                (_, "s" | "v") => {
                    let e = self.plain(&expr.clone().unwrap_or_default());
                    let how = if generated == "s" { " STORED" } else { "" };
                    extra.push((format!("generated as `{e}`"), norm(&e)));
                    def.push_str(&format!(" GENERATED ALWAYS AS ({e}){how}"));
                }
                _ if serial => {
                    // The default names the sequence, which only `serial` creates with the column.
                    default = expr.as_deref().map(|e| self.plain(e));
                    def = format!(
                        "{name} {}",
                        if ty == "bigint" {
                            "bigserial"
                        } else if ty == "smallint" {
                            "smallserial"
                        } else {
                            "serial"
                        }
                    );
                }
                _ => {
                    default = expr.as_deref().map(|e| self.plain(e));
                    if let Some(d) = &default {
                        def.push_str(&format!(" DEFAULT {d}"));
                    }
                }
            }
            if notnull && !serial {
                def.push_str(" NOT NULL");
            }
            s.tables[ti].cols.push(Col { name, ty, notnull, default, def: Some(def), extra });
        }
        // Primary keys, UNIQUE, foreign keys, CHECK. (NOT NULL is read from the column.)
        let cons = self.list(&format!(
            "SELECT o.conrelid, o.conname::text, o.contype::text, pg_get_constraintdef(o.oid), \
             array_to_string(ARRAY(SELECT a.attname::text FROM unnest(o.conkey) WITH ORDINALITY k(num, pos) JOIN pg_attribute a ON a.attrelid = o.conrelid AND a.attnum = k.num ORDER BY k.pos), ', '), \
             CASE WHEN o.confrelid <> 0 THEN o.confrelid::regclass::text END, \
             array_to_string(ARRAY(SELECT a.attname::text FROM unnest(o.confkey) WITH ORDINALITY k(num, pos) JOIN pg_attribute a ON a.attrelid = o.confrelid AND a.attnum = k.num ORDER BY k.pos), ', '), \
             o.confupdtype::text, o.confdeltype::text \
             FROM pg_constraint o JOIN pg_class c ON c.oid = o.conrelid WHERE c.relnamespace = {NS} AND o.contype IN ('p', 'u', 'f', 'c') ORDER BY o.conrelid, o.conname"
        ))?;
        let mut lines: Vec<Vec<String>> = s.tables.iter().map(|t| t.cols.iter().filter_map(|c| c.def.clone()).collect()).collect();
        for r in &cons {
            let Some(ti) = table_of(&pg_text(r, 0)) else { continue };
            let (name, kind, def, cols) = (pg_text(r, 1), pg_text(r, 2), self.plain(&pg_text(r, 3)), pg_text(r, 4));
            lines[ti].push(format!("CONSTRAINT {name} {def}"));
            let t = &mut s.tables[ti];
            match kind.as_str() {
                "p" => {
                    t.pk = cols.split(", ").map(str::to_string).collect();
                    t.names.push(("pk".to_string(), name));
                }
                "u" => {
                    t.uniques.push(format!("({cols})"));
                    t.uniques.sort();
                    t.names.push((format!("unique ({cols})"), name));
                }
                "f" => {
                    let mut text = format!("({cols}) REFERENCES {} ({})", self.plain(&pg_text(r, 5)), pg_text(r, 6));
                    if let Some(a) = pg_action(&pg_text(r, 7)) {
                        text.push_str(&format!(" ON UPDATE {a}"));
                    }
                    if let Some(a) = pg_action(&pg_text(r, 8)) {
                        text.push_str(&format!(" ON DELETE {a}"));
                    }
                    t.names.push((format!("foreign key {text}"), name));
                    t.fks.push(text);
                    t.fks.sort();
                }
                _ => {
                    t.names.push((format!("check {}", norm(&def)), name));
                    t.checks.push((def.clone(), norm(&def)));
                    t.checks.sort_by(|a, b| a.1.cmp(&b.1));
                }
            }
        }
        for (t, lines) in s.tables.iter_mut().zip(lines) {
            t.sql = format!("CREATE TABLE {} (\n  {}\n)", t.name, lines.join(",\n  "));
        }
        // Indexes that are not the body of a constraint. The whole definition is compared.
        let indexes = self.list(&format!(
            "SELECT i.relname::text, t.relname::text, x.indisunique, pg_get_indexdef(x.indexrelid), \
             array_to_string(ARRAY(SELECT pg_get_indexdef(x.indexrelid, k, true) FROM generate_series(1, x.indnkeyatts) k), ', ') \
             FROM pg_index x JOIN pg_class i ON i.oid = x.indexrelid JOIN pg_class t ON t.oid = x.indrelid \
             WHERE i.relnamespace = {NS} AND NOT EXISTS (SELECT 1 FROM pg_constraint o WHERE o.conindid = x.indexrelid) ORDER BY i.oid"
        ))?;
        for r in &indexes {
            let (name, table, sql) = (pg_text(r, 0), pg_text(r, 1), self.plain(&pg_text(r, 3)));
            if internal(&name) || internal(&table) {
                continue;
            }
            let toks = lex(&sql);
            let on = toks.iter().position(|t| is(&sql, t, "ON")).unwrap_or(0);
            let detail = Some(norm_toks(&sql, &toks[on..]));
            s.indexes.push(Index { name, table, unique: pg_flag(r, 2), cols: pg_text(r, 4).split(", ").map(str::to_string).collect(), detail, sql });
        }
        for r in &self.list(&format!(
            "SELECT c.relname::text, pg_get_viewdef(c.oid, true) FROM pg_class c WHERE c.relnamespace = {NS} AND c.relkind = 'v' ORDER BY c.oid"
        ))? {
            let name = pg_text(r, 0);
            let body = self.plain(&pg_text(r, 1));
            s.views.push(Other { sql: format!("CREATE VIEW {name} AS {}", body.trim().trim_end_matches(';')), name, table: String::new() });
        }
        let triggers = self.list(&format!(
            "SELECT g.tgname::text, c.relname::text, pg_get_triggerdef(g.oid, true) FROM pg_trigger g JOIN pg_class c ON c.oid = g.tgrelid WHERE c.relnamespace = {NS} AND NOT g.tgisinternal ORDER BY g.oid"
        ))?;
        for r in &triggers {
            let (name, table) = (pg_text(r, 0), pg_text(r, 1));
            if !internal(&table) {
                s.triggers.push(Other { name, table, sql: self.plain(&pg_text(r, 2)) });
            }
        }
        Ok(s)
    }
}

// ---------------------------------------------------------------------------------------
// Comparing two schemas
// ---------------------------------------------------------------------------------------

/// What kind of difference, for the migration writer.
#[derive(Debug, Clone, PartialEq)]
enum Kind {
    NewTable(String),
    GoneTable,
    NewColumn(String, String),
    GoneColumn(String),
    /// A difference inside a table that the database cannot change in place.
    Rebuild(String),
    /// A difference inside a table that one statement settles where the table stands.
    Alter(String),
    /// A difference only its author can settle safely (a change that can lose data).
    ByHand,
    /// Only schema.sql can settle it (the order of columns).
    Order,
    NewIndex(String),
    GoneIndex(String),
    ChangedIndex(String),
    NewOther(&'static str, String),
    GoneOther(&'static str, String),
    ChangedOther(&'static str, String),
}

#[derive(Debug, Clone)]
struct Diff {
    code: &'static str,
    kind: Kind,
    msg: String,
    fix: String,
}

fn list(names: &[String]) -> String {
    format!("({})", names.join(", "))
}

fn rebuild_fix(table: &str) -> String {
    format!(
        "change schema.sql to match, or rebuild `{table}` in a new migration: the database cannot change this in place, and `kumi migrate new <name>` writes the rebuild as comments to review"
    )
}

/// A difference the database cannot settle with a statement of its own.
fn in_place(out: &mut Vec<Diff>, table: &str, code: &'static str, msg: String) {
    out.push(Diff { code, kind: Kind::Rebuild(table.to_string()), msg, fix: rebuild_fix(table) });
}

/// A difference inside table `w`. Where the database changes tables in place and `alter` is
/// the statement that does it, that statement is the fix; otherwise the table is rebuilt.
fn inside(out: &mut Vec<Diff>, w: &Table, code: &'static str, msg: String, alter: Option<String>) {
    match alter.filter(|_| w.in_place) {
        Some(stmt) => out.push(Diff {
            code,
            fix: format!("in a new migration: `{stmt}` (`kumi migrate new <name>` writes it). Or change schema.sql to match"),
            kind: Kind::Alter(stmt),
            msg,
        }),
        None if w.in_place => out.push(Diff {
            code,
            kind: Kind::ByHand,
            msg,
            fix: format!("change schema.sql to match, or settle it with an `ALTER TABLE {} ...` in a new migration", w.name),
        }),
        None => in_place(out, &w.name, code, msg),
    }
}

fn diff_table(h: &Table, w: &Table, out: &mut Vec<Diff>) {
    let t = &w.name;
    for option in ["WITHOUT ROWID", "STRICT", "AUTOINCREMENT"] {
        match (w.options.contains(&option), h.options.contains(&option)) {
            (true, false) => in_place(out, t, "E203", format!("table `{t}` is {option} in schema.sql, but not after the migrations")),
            (false, true) => in_place(out, t, "E203", format!("table `{t}` is {option} after the migrations, but not in schema.sql")),
            _ => {}
        }
    }
    for (wc, hc) in w.cols.iter().filter_map(|wc| h.col(&wc.name).map(|hc| (wc, hc))) {
        let c = format!("`{t}.{}`", wc.name);
        let shown = |ty: &str| if ty.is_empty() { "untyped".to_string() } else { ty.to_string() };
        if norm(&wc.ty) != norm(&hc.ty) {
            let msg = format!("column {c} is {} in schema.sql and {} after the migrations", shown(&wc.ty), shown(&hc.ty));
            if w.in_place {
                // Not written by `migrate new`: a change of type can lose data (a number rounded, a text cut).
                let fix = format!(
                    "in a new migration: `ALTER TABLE {t} ALTER COLUMN {} TYPE {};`, with `USING <expression>` when the values need converting. Or change schema.sql to match",
                    wc.name, wc.ty
                );
                out.push(Diff { code: "E204", kind: Kind::ByHand, msg, fix });
            } else {
                in_place(out, t, "E204", msg);
            }
        }
        if wc.notnull != hc.notnull {
            let word = |nn: bool| if nn { "NOT NULL" } else { "nullable" };
            let alter = format!("ALTER TABLE {t} ALTER COLUMN {} {} NOT NULL;", wc.name, if wc.notnull { "SET" } else { "DROP" });
            inside(out, w, "E204", format!("column {c} is {} in schema.sql and {} after the migrations", word(wc.notnull), word(hc.notnull)), Some(alter));
        }
        if wc.default.as_deref().map(norm) != hc.default.as_deref().map(norm) {
            let word = |d: &Option<String>| d.as_ref().map(|d| format!("has DEFAULT {d}")).unwrap_or_else(|| "has no default".to_string());
            let alter = match &wc.default {
                Some(d) => format!("ALTER TABLE {t} ALTER COLUMN {} SET DEFAULT {d};", wc.name),
                None => format!("ALTER TABLE {t} ALTER COLUMN {} DROP DEFAULT;", wc.name),
            };
            inside(out, w, "E204", format!("column {c} {} in schema.sql and {} after the migrations", word(&wc.default), word(&hc.default)), Some(alter));
        }
        if wc.extra.iter().map(|e| &e.1).ne(hc.extra.iter().map(|e| &e.1)) {
            let word = |e: &[(String, String)]| if e.is_empty() { "plain".to_string() } else { e.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ") };
            inside(out, w, "E204", format!("column {c} is {} in schema.sql and {} after the migrations", word(&wc.extra), word(&hc.extra)), None);
        }
    }
    if w.pk.len() != h.pk.len() || w.pk.iter().zip(&h.pk).any(|(a, b)| !same(a, b)) {
        let mut alter: Vec<String> = h.drop_constraint("pk").into_iter().collect();
        if !w.pk.is_empty() {
            alter.push(format!("ALTER TABLE {t} ADD PRIMARY KEY {};", list(&w.pk)));
        }
        let msg = format!("the primary key of `{t}` is {} in schema.sql and {} after the migrations", list(&w.pk), list(&h.pk));
        inside(out, w, "E204", msg, Some(alter.join(" ")));
    }
    for u in &w.uniques {
        if !h.uniques.iter().any(|x| same(x, u)) && w.in_place {
            let msg = format!("table `{t}` has UNIQUE {u} in schema.sql, but not after the migrations");
            inside(out, w, "E205", msg, Some(format!("ALTER TABLE {t} ADD UNIQUE {u};")));
        } else if !h.uniques.iter().any(|x| same(x, u)) {
            out.push(Diff {
                code: "E205",
                kind: Kind::Rebuild(t.clone()),
                msg: format!("table `{t}` has UNIQUE {u} in schema.sql, but not after the migrations"),
                fix: format!(
                    "a UNIQUE constraint cannot be added to an existing table: write it in schema.sql as its own statement, `CREATE UNIQUE INDEX <name> ON {t} {u};`, and create that index in a new migration. Or rebuild `{t}`"
                ),
            });
        }
    }
    for u in &h.uniques {
        if !w.uniques.iter().any(|x| same(x, u)) {
            inside(
                out,
                w,
                "E205",
                format!("table `{t}` has UNIQUE {u} after the migrations, but not in schema.sql"),
                h.drop_constraint(&format!("unique {u}")),
            );
        }
    }
    for f in &w.fks {
        if !h.fks.iter().any(|x| same(x, f)) {
            let alter = format!("ALTER TABLE {t} ADD FOREIGN KEY {f};");
            inside(out, w, "E206", format!("table `{t}` has the foreign key {f} in schema.sql, but not after the migrations"), Some(alter));
        }
    }
    for f in &h.fks {
        if !w.fks.iter().any(|x| same(x, f)) {
            let msg = format!("table `{t}` has the foreign key {f} after the migrations, but not in schema.sql");
            inside(out, w, "E206", msg, h.drop_constraint(&format!("foreign key {f}")));
        }
    }
    for (text, n) in &w.checks {
        if !h.checks.iter().any(|x| x.1 == *n) {
            inside(out, w, "E206", format!("table `{t}` has {text} in schema.sql, but not after the migrations"), Some(format!("ALTER TABLE {t} ADD {text};")));
        }
    }
    for (text, n) in &h.checks {
        if !w.checks.iter().any(|x| x.1 == *n) {
            inside(out, w, "E206", format!("table `{t}` has {text} after the migrations, but not in schema.sql"), h.drop_constraint(&format!("check {n}")));
        }
    }
    // Columns only one side has. A new column lands at the end of the table, so where
    // schema.sql puts it matters too: `SELECT *` and a bare `INSERT ... VALUES` go by position.
    let gone: Vec<&Col> = h.cols.iter().filter(|hc| w.col(&hc.name).is_none()).collect();
    for (i, wc) in w.cols.iter().enumerate() {
        if h.col(&wc.name).is_some() {
            continue;
        }
        let msg = format!("column `{t}.{}` is in schema.sql, but no migration adds it", wc.name);
        if wc.notnull && wc.default.is_none() && gone.is_empty() && !wc.extra.iter().any(|e| e.0.starts_with("generated")) {
            let fix = format!(
                "it is NOT NULL and has no default, so it cannot be added to a table that may hold rows. Give it a DEFAULT in schema.sql, or rebuild `{t}` in a new migration with a value for the rows that exist (`kumi migrate new <name>` writes the rebuild as comments)"
            );
            if w.in_place {
                let fix = format!(
                    "it is NOT NULL and has no default, so it cannot be added to a table that may hold rows. Give it a DEFAULT in schema.sql, or in a new migration add it without NOT NULL, give the rows that exist a value with an UPDATE, then `ALTER TABLE {t} ALTER COLUMN {} SET NOT NULL;`",
                    wc.name
                );
                out.push(Diff { code: "E204", kind: Kind::ByHand, msg, fix });
                continue;
            }
            out.push(Diff { code: "E204", kind: Kind::Rebuild(t.clone()), msg, fix });
            continue;
        }
        let add = format!("ALTER TABLE {t} ADD COLUMN {};", wc.def.clone().unwrap_or_else(|| format!("{} {}", wc.name, wc.ty)));
        let mut fix = format!("add it in a new migration: `{add}` (`kumi migrate new <name>` writes it). Or remove it from schema.sql");
        if w.cols[i + 1..].iter().any(|later| h.col(&later.name).is_some()) {
            fix.push_str(&format!(". A column added to an existing table comes last, so also move `{}` to the end of `{t}` in schema.sql", wc.name));
        }
        if let [old] = gone.as_slice() {
            fix.push_str(&format!(
                ". If `{}` was renamed to `{}`, write `ALTER TABLE {t} RENAME COLUMN {} TO {};` instead",
                old.name, wc.name, old.name, wc.name
            ));
        }
        out.push(Diff { code: "E204", kind: Kind::NewColumn(t.clone(), wc.name.clone()), msg, fix });
    }
    for hc in &gone {
        out.push(Diff {
            code: "E204",
            kind: Kind::GoneColumn(t.clone()),
            msg: format!("column `{t}.{}` exists after the migrations, but is not in schema.sql", hc.name),
            fix: format!("add it to schema.sql, or drop it in a new migration (its data is lost): `ALTER TABLE {t} DROP COLUMN {};`", hc.name),
        });
    }
    let order = |a: &Table, b: &Table| a.cols.iter().filter(|c| b.col(&c.name).is_some()).map(|c| c.name.to_ascii_lowercase()).collect::<Vec<_>>();
    let (in_schema, in_db) = (order(w, h), order(h, w));
    if in_schema != in_db {
        out.push(Diff {
            code: "E204",
            kind: Kind::Order,
            msg: format!("the columns of `{t}` are in a different order: schema.sql has {}, the migrations give {}", list(&in_schema), list(&in_db)),
            fix: format!(
                "put them in the order the migrations give in schema.sql: {}. `SELECT *` and an INSERT without a column list go by position, and a column added to an existing table always comes last",
                list(&in_db)
            ),
        });
    }
}

fn diff_others(what: &'static str, have: &[Other], want: &[Other], out: &mut Vec<Diff>) {
    for w in want {
        match have.iter().find(|h| same(&h.name, &w.name)) {
            None => out.push(Diff {
                code: "E206",
                kind: Kind::NewOther(what, w.name.clone()),
                msg: format!("{what} `{}` is in schema.sql, but no migration creates it", w.name),
                fix: "create it in a new migration (`kumi migrate new <name>` writes it), or remove it from schema.sql".to_string(),
            }),
            Some(h) if norm(&h.sql) != norm(&w.sql) => out.push(Diff {
                code: "E206",
                kind: Kind::ChangedOther(what, w.name.clone()),
                msg: format!("{what} `{}` is defined differently in schema.sql and by the migrations", w.name),
                fix: "drop and create it again in a new migration (`kumi migrate new <name>` writes it), or change schema.sql to match".to_string(),
            }),
            Some(_) => {}
        }
    }
    for h in have {
        if !want.iter().any(|w| same(&w.name, &h.name)) {
            out.push(Diff {
                code: "E206",
                kind: Kind::GoneOther(what, h.name.clone()),
                msg: format!("the migrations create {what} `{}`, which is not in schema.sql", h.name),
                fix: format!("add it to schema.sql, or drop it in a new migration: `DROP {} {};`", what.to_ascii_uppercase(), h.name),
            });
        }
    }
}

/// Tables only the migrations have, each with the one table only schema.sql has that has exactly
/// its columns: the same table under another name.
fn renamed_tables(have: &Schema, want: &Schema) -> Vec<(String, String)> {
    let gone: Vec<&Table> = have.tables.iter().filter(|t| want.table(&t.name).is_none()).collect();
    let new: Vec<&Table> = want.tables.iter().filter(|t| have.table(&t.name).is_none()).collect();
    let alike =
        |a: &Table, b: &Table| a.cols.len() == b.cols.len() && a.cols.iter().zip(&b.cols).all(|(x, y)| same(&x.name, &y.name) && norm(&x.ty) == norm(&y.ty));
    let only = |all: &[&Table], t: &Table| -> Option<String> {
        let mut found = all.iter().filter(|x| alike(x, t));
        found.next().filter(|_| found.next().is_none()).map(|x| x.name.clone())
    };
    gone.iter().filter_map(|g| Some((g.name.clone(), only(&new, g).filter(|n| want.table(n).is_some_and(|n| only(&gone, n).is_some()))?))).collect()
}

/// Everything in which `have` (what the migrations build) differs from `want` (schema.sql).
fn diff(have: &Schema, want: &Schema) -> Vec<Diff> {
    let mut out = Vec::new();
    for w in &want.tables {
        match have.table(&w.name) {
            None => out.push(Diff {
                code: "E203",
                kind: Kind::NewTable(w.name.clone()),
                msg: format!("table `{}` is in schema.sql, but no migration creates it", w.name),
                fix: format!(
                    "create it in a new migration (`kumi migrate new add_{}` writes the SQL), or remove the table from schema.sql",
                    w.name.to_ascii_lowercase()
                ),
            }),
            Some(h) => diff_table(h, w, &mut out),
        }
    }
    let renamed = renamed_tables(have, want);
    for h in &have.tables {
        if want.table(&h.name).is_none() {
            let fix = match renamed.iter().find(|(from, _)| *from == h.name) {
                Some((from, to)) => format!(
                    "`{to}` in schema.sql has exactly its columns: if it is this table renamed, `ALTER TABLE {from} RENAME TO {to};` in a new migration keeps its rows (`kumi migrate new <name>` writes it). If not, `DROP TABLE {from};` (its rows are lost)"
                ),
                None => format!("add the table to schema.sql, or drop it in a new migration (its rows are lost): `DROP TABLE {};`", h.name),
            };
            out.push(Diff { code: "E203", kind: Kind::GoneTable, msg: format!("the migrations create table `{}`, which is not in schema.sql", h.name), fix });
        }
    }
    // An index of a table only one side has is part of that table's difference.
    let both = |table: &str| have.table(table).is_some() && want.table(table).is_some();
    for w in want.indexes.iter().filter(|w| both(&w.table)) {
        match have.index(&w.name) {
            None => out.push(Diff {
                code: "E205",
                kind: Kind::NewIndex(w.name.clone()),
                msg: format!("index `{}` is in schema.sql, but no migration creates it", w.name),
                fix: format!("create it in a new migration: `{};` (`kumi migrate new <name>` writes it). Or remove it from schema.sql", w.sql),
            }),
            Some(h) if !same(&h.table, &w.table) || h.unique != w.unique || h.cols != w.cols || h.detail != w.detail => out.push(Diff {
                code: "E205",
                kind: Kind::ChangedIndex(w.name.clone()),
                msg: format!("index `{}` is {} in schema.sql and {} after the migrations", w.name, w.describe(), h.describe()),
                fix: format!("in a new migration: `DROP INDEX {}; {};` (`kumi migrate new <name>` writes it). Or change schema.sql to match", w.name, w.sql),
            }),
            Some(_) => {}
        }
    }
    for h in have.indexes.iter().filter(|h| both(&h.table)) {
        if want.index(&h.name).is_none() {
            out.push(Diff {
                code: "E205",
                kind: Kind::GoneIndex(h.name.clone()),
                msg: format!("the migrations create index `{}`, which is not in schema.sql", h.name),
                fix: format!("add it to schema.sql, or drop it in a new migration: `DROP INDEX {};` (`kumi migrate new <name>` writes it)", h.name),
            });
        }
    }
    diff_others("view", &have.views, &want.views, &mut out);
    diff_others("trigger", &have.triggers, &want.triggers, &mut out);
    out
}

// ---------------------------------------------------------------------------------------
// Building both sides
// ---------------------------------------------------------------------------------------

/// A problem that stops the comparison, as one diagnostic.
struct Problem {
    file: String,
    msg: String,
    fix: String,
}

fn want_schema(db: Database, schema_sql: &str) -> Result<Schema, Problem> {
    let stop = |msg: String| Problem {
        file: "schema.sql".to_string(),
        msg: format!("does not load: {msg}"),
        fix: "correct that statement in schema.sql first: nothing is compared with a schema that does not load".to_string(),
    };
    let mut s = scratch(db)?;
    s.run(schema_sql, false).map_err(|f| match &f.at {
        Some((n, begins)) => stop(format!("statement {n}, `{begins}`: {}", f.msg)),
        None => stop(f.msg),
    })?;
    s.schema().map_err(stop)
}

/// Something about a migration that does not stop the build: it runs on an empty database,
/// and may not on one that holds rows.
struct Warning {
    file: String,
    msg: String,
    fix: String,
}

const WARNING: &str = "E208";

fn print_warnings(list: &[Warning]) {
    for w in list {
        eprintln!("warning[{WARNING}] {}: {}\n  fix: {}", w.file, w.msg, w.fix);
    }
}

/// Where a statement that changes a table as a whole begins: `(table, what it does)`.
enum Risk {
    /// `ALTER TABLE t ADD COLUMN c ... NOT NULL` with no default.
    NotNullColumn(String),
    /// `ALTER TABLE t ALTER COLUMN c SET NOT NULL`.
    SetNotNull(String),
    /// A new CHECK, UNIQUE constraint or unique index.
    Constraint(&'static str),
}

/// What can be told from a migration's text alone: statements that fail when the table they
/// change holds rows the statement does not allow. A table the same file creates holds none,
/// and rows the file itself changed first (an `UPDATE` of the column, or any `UPDATE` or
/// `DELETE` of the table before a new constraint) are taken to have been made to fit.
fn risks(files: &[(String, String)], db: Database) -> Vec<Warning> {
    let mut out = Vec::new();
    for (name, sql) in files {
        let stmts = match db {
            Database::Sqlite => statements(sql),
            Database::Postgres => pg_statements(sql),
        };
        // Lower-case names of tables this file created, and `(table, column)` pairs it gave a value to.
        let (mut created, mut changed, mut filled): (BTreeSet<String>, BTreeSet<String>, BTreeSet<(String, String)>) = Default::default();
        for text in stmts {
            let toks = lex(text);
            let word = |i: usize, w: &str| toks.get(i).is_some_and(|t| is(text, t, w));
            let name_at = |i: usize| toks.get(i).filter(|t| t.k != K::Punct && t.k != K::Str).map(|t| ident(text, t).to_ascii_lowercase());
            // Skip `IF [NOT] EXISTS`, `ONLY` and a schema in front of a name.
            let table_at = |mut i: usize| {
                while word(i, "IF") || word(i, "NOT") || word(i, "EXISTS") || word(i, "ONLY") {
                    i += 1;
                }
                if toks.get(i + 1).is_some_and(|t| punct(text, t, ".")) {
                    i += 2;
                }
                (name_at(i), i + 1)
            };
            let has = |from: usize, w: &str| toks[from.min(toks.len())..].iter().any(|t| is(text, t, w));
            let mut risk: Option<(String, Risk)> = None;
            if word(0, "CREATE") && (word(1, "TABLE") || (word(2, "TABLE") && (word(1, "TEMP") || word(1, "TEMPORARY") || word(1, "UNLOGGED")))) {
                let at = if word(1, "TABLE") { 2 } else { 3 };
                created.extend(table_at(at).0);
            } else if word(0, "UPDATE") {
                if let (Some(t), after) = table_at(1) {
                    changed.insert(t.clone());
                    // Every name between SET and WHERE that an `=` follows is a column given a value.
                    let end = toks.iter().position(|x| is(text, x, "WHERE")).unwrap_or(toks.len());
                    for i in after..end {
                        if toks.get(i + 1).is_some_and(|x| punct(text, x, "=")) {
                            filled.extend(name_at(i).map(|c| (t.clone(), c)));
                        }
                    }
                }
            } else if word(0, "DELETE") && word(1, "FROM") {
                changed.extend(table_at(2).0);
            } else if word(0, "CREATE") && word(1, "UNIQUE") && word(2, "INDEX") {
                if let Some(on) = toks.iter().position(|x| is(text, x, "ON")) {
                    risk = table_at(on + 1).0.map(|t| (t, Risk::Constraint("a unique index")));
                }
            } else if word(0, "ALTER")
                && word(1, "TABLE")
                && let (Some(t), after) = table_at(2)
            {
                let column = |i: usize| name_at(if word(i, "COLUMN") { i + 1 } else { i });
                if word(after, "ADD") {
                    let i = after + 1;
                    if word(i, "CONSTRAINT") || word(i, "CHECK") || word(i, "UNIQUE") {
                        if has(i, "CHECK") {
                            risk = Some((t, Risk::Constraint("a CHECK constraint")));
                        } else if has(i, "UNIQUE") {
                            risk = Some((t, Risk::Constraint("a UNIQUE constraint")));
                        }
                    } else if !word(i, "PRIMARY") && !word(i, "FOREIGN") {
                        let i = if word(i, "COLUMN") { i + 1 } else { i };
                        let i = if word(i, "IF") { i + 3 } else { i };
                        if let Some(c) = name_at(i) {
                            let not_null = toks.windows(2).any(|w| is(text, &w[0], "NOT") && is(text, &w[1], "NULL"));
                            if has(i, "DEFAULT") || has(i, "GENERATED") {
                                // Rows that exist get the default.
                                filled.insert((t, c));
                            } else if not_null {
                                risk = Some((t, Risk::NotNullColumn(c)));
                            }
                        }
                    }
                } else if word(after, "ALTER") {
                    let at = if word(after + 1, "COLUMN") { after + 2 } else { after + 1 };
                    if word(at + 1, "SET") && word(at + 2, "NOT") && word(at + 3, "NULL") {
                        risk = column(after + 1).map(|c| (t, Risk::SetNotNull(c)));
                    }
                }
            }
            let Some((table, risk)) = risk else { continue };
            if created.contains(&table) {
                continue;
            }
            let begins: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(70).collect();
            let unseen = "`kumi check` runs migrations on an empty database, with the seed's rows when they fit, so it cannot see this for the rows a real database holds";
            match risk {
                Risk::NotNullColumn(c) => out.push(Warning {
                    file: path(name),
                    msg: format!("`{begins}` adds `{table}.{c}` as NOT NULL without a default: it fails on a database where `{table}` has rows. {unseen}"),
                    fix: format!(
                        "if no real database has applied this file yet: add the column without NOT NULL (or with a DEFAULT), give the rows a value (`UPDATE {table} SET {c} = ...`), then `ALTER TABLE {table} ALTER COLUMN {c} SET NOT NULL`, all in this file{}. If `{table}` is certain to be empty everywhere, nothing needs doing",
                        if db == Database::Sqlite { " (on SQLite the last step is a rebuild of the table, which `kumi migrate new` drafts)" } else { "" }
                    ),
                }),
                Risk::SetNotNull(c) if !filled.contains(&(table.clone(), c.clone())) => out.push(Warning {
                    file: path(name),
                    msg: format!("`{begins}` makes `{table}.{c}` NOT NULL, and nothing earlier in this file gives that column a value: it fails on a database where a row holds NULL there. {unseen}"),
                    fix: format!("if no real database has applied this file yet: put `UPDATE {table} SET {c} = ... WHERE {c} IS NULL` before it. If no row can hold NULL there, nothing needs doing"),
                }),
                Risk::Constraint(what) if !changed.contains(&table) => out.push(Warning {
                    file: path(name),
                    msg: format!("`{begins}` adds {what} to `{table}`, and nothing earlier in this file changes that table's rows: it fails on a database whose rows break it. {unseen}"),
                    fix: format!("if no real database has applied this file yet: make the rows fit first (an `UPDATE` or `DELETE` of `{table}` before this statement). If no row can break it, nothing needs doing"),
                }),
                _ => {}
            }
        }
    }
    out
}

/// Run the migrations on an empty database, the way a server that has seen none of them would.
/// With `seed` (the app's seed file), each migration is first tried on a database that holds
/// the seed's rows, when those rows fit the database the migrations before it build: a
/// migration that runs on an empty database and fails on rows is the kind that fails at a
/// server's start. Such a failure is a warning, added to `warnings`.
fn have_schema(db: Database, files: &[(String, String)], seed: Option<&str>, warnings: &mut Vec<Warning>) -> Result<(Box<dyn Scratch>, Schema), Problem> {
    let internal = |msg: String| Problem { file: format!("{DIR}/"), msg, fix: "report this: the checker could not use its scratch database".to_string() };
    let expanded_seed = seed.filter(|rows| !rows.trim().is_empty()).map(|rows| kumi_rt::time::expand_seed_clock(rows, kumi_rt::run::now_ms()));
    {
        let mut s = scratch(db)?;
        for (name, sql) in files {
            if let Some(Err(f)) = expanded_seed.as_deref().and_then(|rows| s.rehearse(rows, sql)) {
                let at = f.at.map(|(n, start)| format!("statement {n} (`{start}`): ")).unwrap_or_default();
                warnings.push(Warning {
                    file: path(name),
                    msg: format!("runs on an empty database, but not on one that holds the seed file's rows (they fit the database the migrations before it build): {at}{}", f.msg),
                    fix: "a database with rows like these would refuse to start on this migration. If no real database has applied this file yet, change it: fill in or correct the rows before the statement that fails. If one has, its rows allowed it, and nothing needs doing".to_string(),
                });
            }
            s.run(sql, true).map_err(|f| {
                let at = f.at.map(|(n, start)| format!("statement {n} (`{start}`): ")).unwrap_or_default();
                Problem {
                    file: path(name),
                    msg: format!("does not run on a database built by the migrations before it: {at}{}", f.msg),
                    fix: f.fix.unwrap_or_else(|| "fix the SQL; each migration starts from what the earlier ones leave".to_string()),
                }
            })?;
        }
        let schema = s.schema().map_err(internal)?;
        Ok((s, schema))
    }
}

/// The key a passing check is remembered under: everything that decides it.
fn check_key(rules: &str, server: &str, schema: &str, seed: Option<&str>, files: &[(String, String)]) -> String {
    let mut inputs = format!("{rules}\0{server}\0{schema}\0{}\0{}\0", seed.is_some(), seed.unwrap_or(""));
    for (name, sql) in files {
        inputs.push_str(&format!("{name}\0{sql}\0"));
    }
    sha(&inputs)
}

/// Checks that need no compiler, run with the other spec and SQL checks.
pub fn check(app: &App, d: &mut Diags) {
    let Some((files, unread)) = read(&app.root) else { return };
    if app.external_migrations {
        d.fix(
            "E003",
            &format!("{DIR}/"),
            "[db] migrations = \"external\" cannot be used alongside a migrations/ folder",
            "remove migrations/ when an external tool manages the schema, or set migrations = \"kumi\" in kumi.toml",
        );
        return;
    }
    for (name, e) in &unread {
        d.err("E201", &path(name), format!("cannot be read: {e}"));
    }
    check_files(&files, d);
    if !d.ok() {
        return;
    }
    if files.is_empty() {
        d.fix(
            "E201",
            &format!("{DIR}/"),
            "the folder holds no migration, so the migrations build an empty database",
            "run `kumi migrate new init` to write the first migration from schema.sql, or delete the folder",
        );
        return;
    }
    // A pass is remembered under a checksum of everything it depends on, like every other
    // result of the build: with nothing changed, the check costs reading the files. That is
    // the CLI itself, which database the app is written for (the same files are checked by
    // different rules on each), for PostgreSQL the server and its version, the schema, the
    // seed the migrations are tried on, and every migration.
    let server = match app.database {
        Database::Sqlite => Some("sqlite".to_string()),
        // With no server to name, nothing is remembered; the check below says why there is none.
        Database::Postgres => crate::pg::server_stamp().ok(),
    };
    let key = check_key(RULES, server.as_deref().unwrap_or(""), &app.schema, app.seed.as_deref(), &files);
    let passed = app.root.join(".kumi").join("migrations.ok");
    if server.is_some() && std::fs::read_to_string(&passed).is_ok_and(|k| k == key) {
        return;
    }
    let mut warnings = risks(&files, app.database);
    match (want_schema(app.database, &app.schema), have_schema(app.database, &files, app.seed.as_deref(), &mut warnings)) {
        (Err(p), _) | (_, Err(p)) => d.fix("E202", &p.file, p.msg, p.fix),
        (Ok(want), Ok((_, have))) => {
            for x in diff(&have, &want) {
                d.fix(x.code, &format!("{DIR}/"), x.msg, x.fix);
            }
        }
    }
    // Said when the check ran, not on every run that only remembers it: `kumi migrate
    // status` repeats them.
    print_warnings(&warnings);
    if d.ok() && server.is_some() && std::fs::create_dir_all(app.root.join(".kumi")).is_ok() {
        let _ = std::fs::write(&passed, key);
    }
}

// ---------------------------------------------------------------------------------------
// Writing a migration from the difference
// ---------------------------------------------------------------------------------------

fn sha(text: &str) -> String {
    kumi_rt::sha::hex(&kumi_rt::sha::sha256(text.as_bytes()))
}

/// The first migration: a schema, word for word, marked as the baseline for databases
/// that were created from it before the app had migrations.
fn first_migration(schema_sql: &str, what: &str) -> String {
    format!(
        "-- The schema this app's migrations start from: {what}.\n-- kumi:baseline {}\n-- A database created from that schema.sql before the app had migrations already has all of\n-- this: the server finds the checksum above in it and records this file as applied without\n-- running it. A new database is created from schema.sql and has every migration recorded.\n\n{}\n",
        sha(schema_sql),
        schema_sql.trim_end()
    )
}

fn commented(text: &str) -> String {
    text.lines().map(|l| format!("-- {l}\n")).collect()
}

/// The statements that replace a table by one built from its definition in schema.sql,
/// keeping the rows. This is how SQLite changes what `ALTER TABLE` cannot. `now` is the
/// database as it stands, `want` the schema to reach.
fn rebuild(table: &Table, now: &Schema, want: &Schema) -> (Vec<String>, Vec<String>) {
    let Some(have) = now.table(&table.name) else { return (Vec::new(), Vec::new()) };
    let tmp = format!("{}_new", table.name);
    let generated = |c: &Col| c.extra.iter().any(|e| e.0.starts_with("generated"));
    let kept: Vec<&str> = table.cols.iter().filter(|c| have.col(&c.name).is_some() && !generated(c)).map(|c| c.name.as_str()).collect();
    // SQLite reads every view and trigger again when a table is renamed, and stops at one
    // that mentions a table which is gone. So whatever mentions this table, directly or
    // through a view, is dropped first and created again afterwards.
    let mut names = vec![table.name.to_ascii_lowercase()];
    let mentions =
        |sql: &str, names: &[String]| lex(sql).iter().any(|t| matches!(t.k, K::Word | K::Quoted) && names.contains(&ident(sql, t).to_ascii_lowercase()));
    let mut views: Vec<&Other> = Vec::new();
    while let Some(v) = now.views.iter().find(|v| !views.iter().any(|d| d.name == v.name) && mentions(&v.sql, &names)) {
        names.push(v.name.to_ascii_lowercase());
        views.push(v);
    }
    let triggers: Vec<&Other> = now.triggers.iter().filter(|t| !same(&t.table, &table.name) && mentions(&t.sql, &names)).collect();
    let mut out: Vec<String> = triggers.iter().map(|t| format!("DROP TRIGGER {};", t.name)).collect();
    out.extend(views.iter().rev().map(|v| format!("DROP VIEW {};", v.name)));
    out.extend([
        format!("{};", renamed(&table.sql, &tmp)),
        format!("INSERT INTO {tmp} ({}) SELECT {} FROM {};", kept.join(", "), kept.join(", "), table.name),
        format!("DROP TABLE {};", table.name),
        format!("ALTER TABLE {tmp} RENAME TO {};", table.name),
    ]);
    out.extend(want.indexes.iter().filter(|ix| same(&ix.table, &table.name)).map(|ix| format!("{};", ix.sql)));
    out.extend(want.triggers.iter().filter(|x| same(&x.table, &table.name)).map(|x| format!("{};", x.sql)));
    out.extend(want.views.iter().filter(|w| views.iter().any(|v| same(&v.name, &w.name))).map(|w| format!("{};", w.sql)));
    out.extend(want.triggers.iter().filter(|w| triggers.iter().any(|t| same(&t.name, &w.name))).map(|w| format!("{};", w.sql)));
    let mut notes = Vec::new();
    for c in &table.cols {
        if have.col(&c.name).is_none() && c.notnull && c.default.is_none() && !generated(c) {
            notes.push(format!("`{}` is new, NOT NULL and has no default: add it to both lists of the INSERT with the value existing rows get.", c.name));
        }
    }
    for c in &have.cols {
        if table.col(&c.name).is_none() {
            notes.push(format!(
                "`{}` is not in schema.sql: its data is not copied. If it was renamed, pair the old name in the SELECT with the new one in the column list.",
                c.name
            ));
        }
    }
    (out, notes)
}

struct Draft {
    text: String,
    written: usize,
    left: usize,
}

/// A migration that takes `have` (in `db`) towards `want`: the statements that are safe to
/// write, each tried on `db`, and as comments everything that still differs afterwards.
fn draft(db: &mut dyn Scratch, have: &Schema, want: &Schema) -> Result<Draft, String> {
    let mut body = String::new();
    let mut written = 0;
    // A renamed table comes first: what else differs is asked of the database after it.
    for (from, to) in renamed_tables(have, want) {
        let stmt = format!("ALTER TABLE {from} RENAME TO {to};");
        if db.run(&stmt, true).is_ok() {
            body.push_str(&format!(
                "-- `{from}` is gone from schema.sql and `{to}` has exactly its columns: taken as renamed, which keeps the rows.\n{stmt}\n"
            ));
            written += 1;
        }
    }
    let have = &if written > 0 { db.schema()? } else { have.clone() };
    let diffs = diff(have, want);
    let rebuilt: BTreeSet<String> = diffs.iter().filter_map(|x| if let Kind::Rebuild(t) = &x.kind { Some(t.to_ascii_lowercase()) } else { None }).collect();
    // A table that both gains and loses columns may have had one renamed: not guessed at.
    let unclear: BTreeSet<String> = diffs.iter().filter_map(|x| if let Kind::GoneColumn(t) = &x.kind { Some(t.to_ascii_lowercase()) } else { None }).collect();
    let touched = |t: &str| rebuilt.contains(&t.to_ascii_lowercase());
    let index_table = |name: &str| want.index(name).or_else(|| have.index(name)).map(|ix| ix.table.clone()).unwrap_or_default();
    let (mut tables, mut columns, mut alters, mut drops, mut creates) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for x in &diffs {
        match &x.kind {
            Kind::NewTable(t) => {
                if let Some(table) = want.table(t) {
                    tables.push(format!("{};", table.sql));
                    tables.extend(want.indexes.iter().filter(|ix| same(&ix.table, t)).map(|ix| format!("{};", ix.sql)));
                    tables.extend(want.triggers.iter().filter(|tr| same(&tr.table, t)).map(|tr| format!("{};", tr.sql)));
                }
            }
            Kind::NewColumn(t, c) if !touched(t) && !unclear.contains(&t.to_ascii_lowercase()) => {
                if let Some(def) = want.table(t).and_then(|table| table.col(c)).and_then(|col| col.def.clone()) {
                    columns.push(format!("ALTER TABLE {t} ADD COLUMN {def};"));
                }
            }
            Kind::Alter(stmt) => alters.push(stmt.clone()),
            Kind::NewIndex(name) if !touched(&index_table(name)) => creates.extend(want.index(name).map(|ix| format!("{};", ix.sql))),
            Kind::GoneIndex(name) if !touched(&index_table(name)) => drops.push(format!("DROP INDEX {name};")),
            Kind::ChangedIndex(name) if !touched(&index_table(name)) => {
                drops.push(format!("DROP INDEX {name};"));
                creates.extend(want.index(name).map(|ix| format!("{};", ix.sql)));
            }
            Kind::NewOther(what, name) | Kind::ChangedOther(what, name) => {
                let (list, word) = if *what == "view" { (&want.views, "VIEW") } else { (&want.triggers, "TRIGGER") };
                let Some(o) = list.iter().find(|o| same(&o.name, name)) else { continue };
                // A new table's triggers are written with the table, a rebuilt one's with the rebuild.
                if *what == "trigger" && (have.table(&o.table).is_none() || touched(&o.table)) {
                    continue;
                }
                if matches!(x.kind, Kind::ChangedOther(..)) {
                    drops.push(format!("DROP {word} {name};"));
                }
                creates.push(format!("{};", o.sql));
            }
            Kind::GoneOther(what, name) => drops.push(format!("DROP {} {name};", what.to_ascii_uppercase())),
            _ => {}
        }
    }
    let mut failed = Vec::new();
    for stmt in tables.into_iter().chain(columns).chain(alters).chain(drops).chain(creates) {
        match db.run(&stmt, true) {
            Ok(()) => {
                body.push_str(&stmt);
                body.push('\n');
                written += 1;
            }
            Err(f) => failed.push((stmt, f.msg)),
        }
    }
    let left = diff(&db.schema()?, want);
    let trial = |db: &mut dyn Scratch, sql: &str| db.run(sql, false).map_err(|f| f.msg);
    let mut text = String::from(
        "-- Written by `kumi migrate new` from the difference between the migrations before this one\n-- and schema.sql. The server runs this file once per database, inside one transaction.\n-- Changes to rows (UPDATE, INSERT, DELETE) belong here too.\n\n",
    );
    text.push_str(&body);
    if left.is_empty() && failed.is_empty() {
        if written == 0 {
            text.push_str("-- The migrations before this one already give schema.sql: nothing to change in the schema.\n");
        }
        return Ok(Draft { text, written, left: 0 });
    }
    text.push_str(&format!(
        "\n-- NOT WRITTEN FOR YOU: {} difference{} from schema.sql remain{}. `kumi check` passes when they are settled.\n",
        left.len(),
        if left.len() == 1 { "" } else { "s" },
        if left.len() == 1 { "s" } else { "" }
    ));
    for (stmt, why) in &failed {
        text.push_str(&format!("--\n-- This would not run: {why}\n{}", commented(stmt)));
    }
    for x in &left {
        // The fix lines are written for `kumi check`, where the migration is yet to be made. Here it is this file.
        let fix =
            x.fix.replace(" (`kumi migrate new <name>` writes it)", "").replace("in a new migration", "in this file").replace("a new migration", "this file");
        text.push_str(&format!("--\n-- {}\n--   fix: {fix}\n", x.msg));
    }
    // After the list, so that trying a rebuild here does not hide what it would settle.
    for t in &want.tables {
        if have.table(&t.name).is_none() || !touched(&t.name) {
            continue;
        }
        let (stmts, notes) = rebuild(t, &db.schema()?, want);
        // Tried inside a savepoint, so that one which does not run leaves no half-built table.
        trial(db, "SAVEPOINT kumi_rebuild")?;
        let tried = match db.run(&stmts.join("\n"), true) {
            Ok(()) => match db.schema() {
                Ok(after) if !diff(&after, want).iter().any(|x| x.msg.contains(&format!("`{}", t.name))) => {
                    "tried on an empty database: with it, the migrations give schema.sql for this table".to_string()
                }
                _ => "tried on an empty database: it runs, but differences remain".to_string(),
            },
            Err(f) => {
                trial(db, "ROLLBACK TO kumi_rebuild")?;
                format!("as written it does not run: {}", f.msg)
            }
        };
        trial(db, "RELEASE kumi_rebuild")?;
        text.push_str(&format!(
            "--\n-- Rebuild of `{0}` ({tried}). It settles every difference listed above that names `{0}`, so write\n-- nothing else for them. It copies every row: read the INSERT, then remove the `--: ` in front of each line.\n",
            t.name
        ));
        for n in notes {
            text.push_str(&format!("--   note: {n}\n"));
        }
        text.push_str(&commented(&stmts.join("\n")).replace("-- ", "--: "));
    }
    Ok(Draft { text, written, left: left.len() + failed.len() })
}

// ---------------------------------------------------------------------------------------
// `kumi migrate ...`
// ---------------------------------------------------------------------------------------

const USAGE: &str = "usage: kumi migrate <command>

  new <name>        write the next migrations/NNNN_<name>.sql, pre-filled with the SQL that takes
                    the migrations so far to schema.sql (new tables, new columns that are nullable
                    or have a default, new, changed and dropped indexes, views and triggers); what
                    it cannot write is listed in the file as comments. With no migrations yet, the
                    file is schema.sql itself
  status            list the migrations and say whether they give schema.sql
  baseline <file>   for an app whose database is older than its migrations: write the first
                    migration from the schema.sql that database was created from
";

struct Settings {
    database: Database,
    external_migrations: bool,
    schema: String,
    /// The seed file's SQL, when the app has one that can be read.
    seed: Option<String>,
}

/// The settings migrations need from kumi.toml, without loading the scripts.
fn settings(root: &Path) -> Result<Settings, String> {
    let text = std::fs::read_to_string(root.join("kumi.toml")).map_err(|e| format!("kumi.toml: {e}"))?;
    let t: toml::Table = text.parse().map_err(|e| format!("kumi.toml: {e}"))?;
    let database = match t.get("database").and_then(|v| v.as_str()) {
        Some("postgres") => Database::Postgres,
        _ => Database::Sqlite,
    };
    let external_migrations = t.get("db").and_then(|v| v.as_table()).and_then(|d| d.get("migrations")).and_then(|v| v.as_str()) == Some("external");
    let file = t.get("schema").and_then(|v| v.as_str()).unwrap_or("schema.sql");
    let schema = crate::spec::read_schema(root, file)?;
    let seed = t.get("seed").and_then(|v| v.as_str()).and_then(|f| std::fs::read_to_string(root.join(f)).ok());
    Ok(Settings { database, external_migrations, schema, seed })
}

fn print_problem(p: &Problem) {
    let mut d = Diags::default();
    d.fix("E202", &p.file, p.msg.clone(), p.fix.clone());
    d.print(false);
}

/// The migration files, after the checks that need no database. Prints and fails on a bad name.
fn files_checked(root: &Path) -> Result<Vec<(String, String)>, i32> {
    let (files, unread) = read(root).unwrap_or_default();
    let mut d = Diags::default();
    for (name, e) in &unread {
        d.err("E201", &path(name), format!("cannot be read: {e}"));
    }
    check_files(&files, &mut d);
    if !d.ok() {
        d.print(false);
        return Err(1);
    }
    Ok(files)
}

fn write_new(root: &Path, file: &str, text: &str) -> Result<(), String> {
    let dir = root.join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{DIR}/: {e}"))?;
    use std::io::Write;
    std::fs::File::create_new(dir.join(file)).and_then(|mut f| f.write_all(text.as_bytes())).map_err(|e| format!("{}: {e}", path(file)))
}

/// Up to how many bytes of statements `kumi migrate new` prints itself. A longer file is named.
const SHOWN: usize = 3_000;

fn new(root: &Path, name: Option<&String>) -> Result<i32, String> {
    let Some(name) = name.filter(|n| crate::spec::is_ident(n)) else {
        return Err("usage: kumi migrate new <name>, the name in lower-case letters, digits and underscores, for example add_tags".to_string());
    };
    let app = settings(root)?;
    if app.external_migrations {
        return Err("[db] migrations = \"external\": an external tool manages this app's schema; set migrations = \"kumi\" in kumi.toml to use `kumi migrate`"
            .to_string());
    }
    let files = match files_checked(root) {
        Ok(f) => f,
        Err(code) => return Ok(code),
    };
    let next = files.iter().filter_map(|(n, _)| number(n)).max().unwrap_or(0).checked_add(1).ok_or("migration number exceeds u64")?;
    let file = format!("{next:04}_{name}.sql");
    if files.is_empty() {
        write_new(root, &file, &first_migration(&app.schema, "schema.sql as it was when this file was written"))?;
        println!("created {} (the whole of schema.sql: this app's first migration)", path(&file));
        println!("next: from now on, change schema.sql and run `kumi migrate new <name>` for each change; `kumi check` holds the two together");
        return Ok(0);
    }
    let (want, (mut db, have)) = match (want_schema(app.database, &app.schema), have_schema(app.database, &files, None, &mut Vec::new())) {
        (Err(p), _) | (_, Err(p)) => {
            print_problem(&p);
            return Ok(1);
        }
        (Ok(w), Ok(h)) => (w, h),
    };
    let d = draft(&mut *db, &have, &want)?;
    write_new(root, &file, &d.text)?;
    let s = |n: usize| if n == 1 { "" } else { "s" };
    match (d.written, d.left) {
        (0, 0) => println!("created {} (the migrations already give schema.sql; the file is for changes to rows)", path(&file)),
        (w, 0) => println!("created {} ({w} statement{}; with it the migrations give schema.sql)", path(&file), s(w)),
        (w, l) => {
            println!("created {} ({w} statement{} written, {l} difference{} left for you: they are listed in the file as comments)", path(&file), s(w), s(l))
        }
    }
    // The file is to be read before it is trusted, so what it holds is said here while that is short.
    let body = d.text.split_once("\n\n").map_or(d.text.as_str(), |(_, b)| b).trim();
    if d.written + d.left > 0 && body.len() <= SHOWN {
        let finish = if d.left > 0 { "finish what the file lists, then " } else { "" };
        println!("\n{body}\n\nnext: {finish}`kumi check`");
    } else {
        println!("next: read the file, then `kumi check`");
    }
    Ok(0)
}

/// What `kumi migrate new <name>` would write for the app in `root`, without writing or
/// printing anything: the file's name, its text, and how many differences it leaves to be
/// written by hand (they are comments in the text). For `kumi component update`, which
/// turns a component's changed schema into the app's next migration.
pub(crate) fn drafted(root: &Path, name: &str) -> Result<(String, String, usize), String> {
    let app = settings(root)?;
    let files = load(root);
    let next = files.iter().filter_map(|(n, _)| number(n)).max().unwrap_or(0).checked_add(1).ok_or("migration number exceeds u64")?;
    let (want, (mut db, have)) = match (want_schema(app.database, &app.schema), have_schema(app.database, &files, None, &mut Vec::new())) {
        (Err(p), _) | (_, Err(p)) => return Err(format!("{}: {}", p.file, p.msg)),
        (Ok(w), Ok(h)) => (w, h),
    };
    let d = draft(&mut *db, &have, &want)?;
    Ok((format!("{next:04}_{name}.sql"), d.text, d.left))
}

fn baseline(root: &Path, from: Option<&String>) -> Result<i32, String> {
    let Some(from) = from else {
        return Err("usage: kumi migrate baseline <file>, the schema.sql the running database was created from (for example: git show <release>:schema.sql > /tmp/old.sql)".to_string());
    };
    let app = settings(root)?;
    if app.external_migrations {
        return Err("[db] migrations = \"external\": an external tool manages this app's schema; set migrations = \"kumi\" in kumi.toml to use `kumi migrate`"
            .to_string());
    }
    if !load(root).is_empty() {
        return Err(format!(
            "this app already has migrations, and a baseline can only be the first one. If a database is older than {DIR}/ and already has some of them, start it once with KUMI_BASELINE=<the last migration it has>"
        ));
    }
    let old = std::fs::read_to_string(from).map_err(|e| format!("{from}: {e}"))?;
    if let Err(p) = want_schema(app.database, &old) {
        return Err(format!("{from} {}", p.msg));
    }
    let file = "0001_baseline.sql";
    write_new(root, file, &first_migration(&old, "the schema.sql that existing databases were created from"))?;
    println!("created {} (checksum {})", path(file), sha(&old));
    println!("next: `kumi migrate new <name>` writes the change from it to today's schema.sql");
    Ok(0)
}

fn status(root: &Path) -> Result<i32, String> {
    let app = settings(root)?;
    if app.external_migrations {
        if read(root).is_some() {
            return Err(format!("[db] migrations = \"external\" cannot be used alongside a {DIR}/ folder"));
        }
        println!("this app uses [db] migrations = \"external\": another tool manages its schema.");
        return Ok(0);
    }
    if read(root).is_none() {
        println!(
            "this app has no {DIR}/ folder. A database is created from schema.sql on first start; after that the server refuses a build whose schema.sql differs."
        );
        println!("`kumi migrate new init` starts a history; from then on the server applies new migrations when it starts.");
        return Ok(0);
    }
    let files = match files_checked(root) {
        Ok(f) => f,
        Err(code) => return Ok(code),
    };
    for (name, sql) in &files {
        match kumi_rt::setup::baselines(sql).first() {
            Some(h) => println!("{name}  (baseline for databases created from the schema.sql with checksum {}...)", &h[..h.len().min(12)]),
            None => println!("{name}"),
        }
    }
    if files.is_empty() {
        println!("{DIR}/ is empty: `kumi migrate new init` writes the first migration from schema.sql");
        return Ok(1);
    }
    let mut warnings = risks(&files, app.database);
    let (want, (db, have)) = match (want_schema(app.database, &app.schema), have_schema(app.database, &files, app.seed.as_deref(), &mut warnings)) {
        (Err(p), _) | (_, Err(p)) => {
            print_problem(&p);
            return Ok(1);
        }
        (Ok(w), Ok(h)) => (w, h),
    };
    print_warnings(&warnings);
    let diffs = diff(&have, &want);
    let filled: Vec<String> = have.tables.iter().filter(|t| db.rows(&t.name) > 0).map(|t| format!("{} ({})", t.name, db.rows(&t.name))).collect();
    if !filled.is_empty() {
        println!(
            "note: on an empty database the migrations leave rows in {}. A new database is created from schema.sql and gets no rows from migrations: what every database needs must also be in the seed file it is created with (KUMI_SEED).",
            filled.join(", ")
        );
    }
    if diffs.is_empty() {
        println!("{} migration{}: together they give schema.sql", files.len(), if files.len() == 1 { "" } else { "s" });
        if !warnings.is_empty() {
            println!(
                "{} warning{} above: \"give schema.sql\" is proved on an empty database. Whether a migration also runs on the rows a real database holds is only tried with the seed file's rows, where they fit; apply to a copy of a real database before a release (docs/deploy.md, \"Looking before applying\").",
                warnings.len(),
                if warnings.len() == 1 { "" } else { "s" }
            );
        }
        return Ok(0);
    }
    let mut d = Diags::default();
    for x in diffs {
        d.fix(x.code, &format!("{DIR}/"), x.msg, x.fix);
    }
    d.print(false);
    println!(
        "{} migration{}: they do not give schema.sql ({} difference{})",
        files.len(),
        if files.len() == 1 { "" } else { "s" },
        d.list.len(),
        if d.list.len() == 1 { "" } else { "s" }
    );
    Ok(1)
}

/// Apply purely additive/in-place schema changes (new tables, new columns with defaults or
/// NULL, index/view/trigger updates) directly to an existing SQLite development database
/// inside one transaction so developer rows survive `schema.sql` edits.
///
/// Returns `Ok(Some(n))` when the live database now matches `want_schema` with all rows kept
/// (`n` statements applied), or `Ok(None)` when a destructive change (dropped/changed table
/// or column, or a statement SQLite rejects on live rows) requires rebuilding from seed.
pub fn apply_dev_sqlite(db_path: &Path, want_schema: &str, migrations: &[(String, String)]) -> Result<Option<usize>, String> {
    if !db_path.is_file() {
        return Ok(None);
    }
    let mut want_db = SqliteScratch::new()?;
    if want_db.run(want_schema, false).is_err() {
        return Ok(None);
    }
    let want = want_db.schema()?;
    let live = SqliteScratch::open_file(db_path)?;
    let have = live.schema()?;
    let diffs = diff(&have, &want);
    if diffs.is_empty() {
        if sync_dev_meta(&live.conn, want_schema, migrations).is_err() {
            return Ok(None);
        }
        return Ok(Some(0));
    }
    for x in &diffs {
        match &x.kind {
            Kind::NewTable(_)
            | Kind::NewColumn(_, _)
            | Kind::NewIndex(_)
            | Kind::GoneIndex(_)
            | Kind::ChangedIndex(_)
            | Kind::NewOther(_, _)
            | Kind::ChangedOther(_, _)
            | Kind::GoneOther(_, _) => {}
            _ => return Ok(None),
        }
    }
    let (mut tables, mut columns, mut drops, mut creates) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for x in &diffs {
        match &x.kind {
            Kind::NewTable(t) => {
                if let Some(table) = want.table(t) {
                    tables.push(format!("{};", table.sql));
                    tables.extend(want.indexes.iter().filter(|ix| same(&ix.table, t)).map(|ix| format!("{};", ix.sql)));
                    tables.extend(want.triggers.iter().filter(|tr| same(&tr.table, t)).map(|tr| format!("{};", tr.sql)));
                }
            }
            Kind::NewColumn(t, c) => {
                if let Some(def) = want.table(t).and_then(|table| table.col(c)).and_then(|col| col.def.clone()) {
                    columns.push(format!("ALTER TABLE {t} ADD COLUMN {def};"));
                } else {
                    return Ok(None);
                }
            }
            Kind::NewIndex(name) => creates.extend(want.index(name).map(|ix| format!("{};", ix.sql))),
            Kind::GoneIndex(name) => drops.push(format!("DROP INDEX {name};")),
            Kind::ChangedIndex(name) => {
                drops.push(format!("DROP INDEX {name};"));
                creates.extend(want.index(name).map(|ix| format!("{};", ix.sql)));
            }
            Kind::NewOther(what, name) | Kind::ChangedOther(what, name) => {
                let (list, word) = if *what == "view" { (&want.views, "VIEW") } else { (&want.triggers, "TRIGGER") };
                let Some(o) = list.iter().find(|o| same(&o.name, name)) else { continue };
                if *what == "trigger" && have.table(&o.table).is_none() {
                    continue;
                }
                if matches!(x.kind, Kind::ChangedOther(..)) {
                    drops.push(format!("DROP {word} {name};"));
                }
                creates.push(format!("{};", o.sql));
            }
            Kind::GoneOther(what, name) => drops.push(format!("DROP {} {name};", what.to_ascii_uppercase())),
            _ => return Ok(None),
        }
    }
    let stmts: Vec<String> = tables.into_iter().chain(columns).chain(drops).chain(creates).collect();
    if stmts.is_empty() {
        return Ok(None);
    }
    if live.conn.execute_batch("BEGIN IMMEDIATE;").is_err() {
        return Ok(None);
    }
    for stmt in &stmts {
        if live.conn.execute_batch(stmt).is_err() {
            let _ = live.conn.execute_batch("ROLLBACK;");
            return Ok(None);
        }
    }
    let after = match live.schema() {
        Ok(s) => s,
        Err(_) => {
            let _ = live.conn.execute_batch("ROLLBACK;");
            return Ok(None);
        }
    };
    let fk_ok = live.list("PRAGMA foreign_key_check", |r| r.get::<_, String>(0)).is_ok_and(|rows| rows.is_empty());
    if !diff(&after, &want).is_empty() || !fk_ok || sync_dev_meta(&live.conn, want_schema, migrations).is_err() {
        let _ = live.conn.execute_batch("ROLLBACK;");
        return Ok(None);
    }
    if live.conn.execute_batch("COMMIT;").is_err() {
        let _ = live.conn.execute_batch("ROLLBACK;");
        return Ok(None);
    }
    Ok(Some(stmts.len()))
}

fn sync_dev_meta(conn: &Connection, want_schema: &str, migrations: &[(String, String)]) -> Result<(), String> {
    let e = |e: rusqlite::Error| e.to_string();
    let sum = sha(want_schema);
    conn.execute("INSERT OR REPLACE INTO kumi_meta (key, value) VALUES ('schema', ?1)", [sum]).map_err(e)?;
    if !migrations.is_empty() {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS kumi_migrations (name TEXT PRIMARY KEY, checksum TEXT NOT NULL, applied_ms BIGINT NOT NULL, how TEXT NOT NULL);",
        )
        .map_err(e)?;
        let now = kumi_rt::run::now_ms();
        for (name, sql) in migrations {
            let msum = kumi_rt::setup::checksum(sql);
            conn.execute(
                "INSERT OR IGNORE INTO kumi_migrations (name, checksum, applied_ms, how) VALUES (?1, ?2, ?3, 'dev-additive')",
                rusqlite::params![name, msum, now],
            )
            .map_err(e)?;
        }
    }
    Ok(())
}

/// `kumi migrate ...`. Returns the process exit code.
pub fn command(root: &Path, args: &[String]) -> i32 {
    let r = match args.first().map(String::as_str) {
        Some("new") => new(root, args.get(1)),
        Some("status") => status(root),
        Some("baseline") => baseline(root, args.get(1)),
        _ => {
            eprint!("{USAGE}");
            return 2;
        }
    };
    match r {
        Ok(code) => code,
        Err(e) => {
            eprintln!("kumi: {e}");
            if e.starts_with("usage:") { 2 } else { 1 }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remembered_pass_belongs_to_one_cli_one_database_and_one_seed() {
        let files = vec![("0001_init.sql".to_string(), "CREATE TABLE t (id INTEGER PRIMARY KEY);".to_string())];
        let base = check_key("cli-1", "sqlite", "CREATE TABLE t (id INTEGER PRIMARY KEY);", None, &files);
        let others = [
            check_key("cli-2", "sqlite", "CREATE TABLE t (id INTEGER PRIMARY KEY);", None, &files),
            // The same files are checked by other rules on the other database, and on another server.
            check_key("cli-1", "PostgreSQL 18.6, kumi's own server", "CREATE TABLE t (id INTEGER PRIMARY KEY);", None, &files),
            check_key("cli-1", "PostgreSQL 17.2, kumi's own server", "CREATE TABLE t (id INTEGER PRIMARY KEY);", None, &files),
            // The migrations are tried on the seed's rows.
            check_key("cli-1", "sqlite", "CREATE TABLE t (id INTEGER PRIMARY KEY);", Some("INSERT INTO t VALUES (1);"), &files),
            check_key("cli-1", "sqlite", "CREATE TABLE t (id INTEGER PRIMARY KEY);", Some(""), &files),
            check_key("cli-1", "sqlite", "CREATE TABLE t (id INTEGER PRIMARY KEY, n INT);", None, &files),
            check_key("cli-1", "sqlite", "CREATE TABLE t (id INTEGER PRIMARY KEY);", None, &[]),
        ];
        let distinct: BTreeSet<&String> = others.iter().chain([&base]).collect();
        assert_eq!(distinct.len(), others.len() + 1);
        assert_eq!(RULES, crate::driver::BUILD);
    }

    fn warned(db: Database, files: &[(&str, &str)]) -> Vec<String> {
        let files: Vec<(String, String)> = files.iter().map(|(n, s)| (n.to_string(), s.to_string())).collect();
        risks(&files, db).into_iter().map(|w| format!("{}: {}", w.file, w.msg)).collect()
    }

    #[test]
    fn statements_that_fail_on_rows_are_told_from_a_migrations_text() {
        const INIT: (&str, &str) =
            ("0001_init.sql", "CREATE TABLE users (id BIGINT PRIMARY KEY, email TEXT);\nCREATE UNIQUE INDEX users_email ON users (email);");
        for db in [Database::Postgres, Database::Sqlite] {
            // The first migration creates what it constrains: no table holds rows yet.
            assert!(warned(db, &[INIT]).is_empty(), "{:?}", warned(db, &[INIT]));
            // A NOT NULL column with no default.
            let w = warned(db, &[INIT, ("0002_name.sql", "ALTER TABLE users ADD COLUMN display_name TEXT NOT NULL;")]);
            assert!(
                w.len() == 1 && w[0].starts_with("migrations/0002_name.sql: ") && w[0].contains("adds `users.display_name` as NOT NULL without a default"),
                "{w:?}"
            );
            // With a default, or nullable, existing rows are fine.
            assert!(warned(db, &[("0002.sql", "ALTER TABLE users ADD COLUMN n BIGINT NOT NULL DEFAULT 0; ALTER TABLE users ADD note TEXT;")]).is_empty());
            // A new unique index or CHECK on a table whose rows the file did not touch.
            let w = warned(
                db,
                &[(
                    "0003.sql",
                    "CREATE UNIQUE INDEX IF NOT EXISTS users_name ON users (display_name);\nALTER TABLE users ADD CONSTRAINT len CHECK (length(email) > 3);",
                )],
            );
            assert!(w.len() == 2 && w[0].contains("adds a unique index to `users`") && w[1].contains("adds a CHECK constraint to `users`"), "{w:?}");
            // After the rows were made to fit, nothing is said.
            assert!(warned(db, &[("0003.sql", "DELETE FROM users WHERE email IS NULL;\nCREATE UNIQUE INDEX users_name ON users (display_name);")]).is_empty());
            // A table the same file creates holds no rows.
            assert!(warned(db, &[("0004.sql", "CREATE TABLE tags (id BIGINT PRIMARY KEY, name TEXT);\nCREATE UNIQUE INDEX tags_name ON tags (name);\nALTER TABLE tags ADD COLUMN kind TEXT NOT NULL;")]).is_empty());
        }
        // SET NOT NULL (PostgreSQL): fine after the column was given a value in the same file, a warning without.
        let backfilled = "ALTER TABLE users ADD COLUMN display_name TEXT;\nUPDATE users SET display_name = email WHERE display_name IS NULL;\nALTER TABLE users ALTER COLUMN display_name SET NOT NULL;";
        assert!(warned(Database::Postgres, &[("0002.sql", backfilled)]).is_empty(), "{:?}", warned(Database::Postgres, &[("0002.sql", backfilled)]));
        let w = warned(Database::Postgres, &[("0002.sql", "ALTER TABLE \"users\" ALTER display_name SET NOT NULL;")]);
        assert!(w.len() == 1 && w[0].contains("makes `users.display_name` NOT NULL, and nothing earlier in this file gives that column a value"), "{w:?}");
        // An UPDATE of another column does not count.
        let w =
            warned(Database::Postgres, &[("0002.sql", "UPDATE users SET email = lower(email);\nALTER TABLE users ALTER COLUMN display_name SET NOT NULL;")]);
        assert_eq!(w.len(), 1, "{w:?}");
    }

    #[test]
    fn a_migration_is_tried_on_rows_when_the_rows_fit() {
        let mut s = SqliteScratch::new().unwrap();
        s.run("CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT);", true).ok().unwrap();
        let rows = "INSERT INTO users (id, email) VALUES (1, 'a@example.com'), (2, 'a@example.com');";
        // Runs on the empty database, fails on these rows.
        let unique = "CREATE UNIQUE INDEX users_email ON users (email);";
        let fared = s.rehearse(rows, unique).expect("the rows fit the database as it stands");
        assert!(fared.is_err_and(|f| f.msg.contains("UNIQUE") && f.at.is_some_and(|(n, _)| n == 1)));
        // Both the rows and the attempt are undone.
        assert_eq!(s.rows("users"), 0);
        assert!(s.schema().unwrap().indexes.is_empty());
        // A migration the rows allow.
        assert!(s.rehearse(rows, "ALTER TABLE users ADD COLUMN n INTEGER NOT NULL DEFAULT 0;").is_some_and(|r| r.is_ok()));
        assert_eq!(s.schema().unwrap().tables[0].cols.len(), 2);
        // Rows that do not fit this stage of the schema say nothing about the migration.
        assert!(s.rehearse("INSERT INTO users (id, email, later) VALUES (1, 'a', 2);", unique).is_none());
        assert!(s.rehearse("INSERT INTO nowhere VALUES (1);", unique).is_none());
        // And the real run still works afterwards.
        s.run(unique, true).ok().unwrap();
        assert_eq!(s.schema().unwrap().indexes.len(), 1);
    }

    #[test]
    fn statements_split_at_semicolons_but_not_inside_a_trigger_or_a_string() {
        let sql = "CREATE TABLE t (a TEXT DEFAULT ';'); -- note; here\nCREATE TRIGGER x AFTER INSERT ON t BEGIN UPDATE t SET a = CASE WHEN a = '' THEN 'x' END; DELETE FROM t; END;\nDROP TABLE t";
        let st = statements(sql);
        assert_eq!(st.len(), 3, "{st:?}");
        assert!(st[0].ends_with("';')") && st[1].ends_with("END") && st[2] == "DROP TABLE t", "{st:?}");
    }

    #[test]
    fn a_table_definition_gives_its_columns_and_checks() {
        let sql = "CREATE TABLE \"inv\" (\n  id INTEGER PRIMARY KEY, -- the id\n  status TEXT NOT NULL DEFAULT 'a,b' CHECK (status IN ('a,b', 'c')),\n  name TEXT COLLATE NOCASE,\n  CHECK (id > 0),\n  UNIQUE (name)\n)";
        let t = table_text(sql);
        let names: Vec<&str> = t.cols.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["id", "status", "name"]);
        assert_eq!(t.cols[1].1, "status TEXT NOT NULL DEFAULT 'a,b' CHECK (status IN ('a,b', 'c'))");
        assert_eq!(t.cols[2].2.as_deref(), Some("NOCASE"));
        assert_eq!(t.checks, ["CHECK (status IN ('a,b', 'c'))", "CHECK (id > 0)"]);
        assert_eq!(renamed(sql, "inv_new"), sql.replace("\"inv\"", "inv_new"));
        assert_eq!(norm("check ( \"Status\" in ('a,b') )"), norm("CHECK (status IN ('a,b'))"));
        assert_ne!(norm("CHECK (status IN ('a'))"), norm("CHECK (status IN ('A'))"));
    }

    #[test]
    fn postgres_sql_splits_at_semicolons_outside_strings_and_bodies() {
        let sql = "CREATE TABLE t (a TEXT DEFAULT ';'); -- note; here\n/* a; /* nested; */ b; */\nCREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $body$ BEGIN NEW.a := 'x;'; RETURN NEW; END $body$;\nCREATE FUNCTION g(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT CASE WHEN n > 0 THEN 1 ELSE 2 END; SELECT n; END;\nINSERT INTO t VALUES (E'it\\'s; fine'), ($$a;b$$);\nSELECT $1";
        let st = pg_statements(sql);
        assert_eq!(st.len(), 5, "{st:?}");
        assert!(
            st[0].ends_with("';')") && st[1].ends_with("$body$") && st[2].ends_with("SELECT n; END") && st[3].ends_with("($$a;b$$)") && st[4] == "SELECT $1",
            "{st:?}"
        );
    }

    #[test]
    fn postgres_migrations_may_not_end_the_transaction_or_touch_the_runtime() {
        let denied = |sql: &str| pg_denied(sql).map(|(msg, _)| msg).unwrap_or_default();
        assert!(denied("COMMIT").contains("BEGIN, COMMIT and ROLLBACK"));
        assert!(denied("  begin transaction").contains("BEGIN, COMMIT and ROLLBACK"));
        assert!(denied("SET search_path TO public").contains("SET SEARCH_PATH"));
        assert!(denied("ALTER TABLE \"kumi_jobs\" ADD COLUMN x int").contains("definition of `kumi_jobs`"));
        assert!(denied("DROP TABLE kumi_outbox").contains("belongs to the runtime"));
        // Rows of the runtime's tables may change, a setting may be made for the migration only,
        // and a word inside a string or a body is not a statement.
        for ok in [
            "UPDATE kumi_jobs SET script = 'a/b' WHERE script = 'a/c'",
            "SET LOCAL lock_timeout = '5s'",
            "SET CONSTRAINTS ALL DEFERRED",
            "INSERT INTO notes (body) VALUES ('commit; drop table kumi_jobs')",
            "DO $$ BEGIN DELETE FROM kumi_outbox; END $$",
            "CREATE TABLE kumi_notes (id int)",
        ] {
            assert_eq!(pg_denied(ok), None, "{ok}");
        }
    }

    #[test]
    fn migration_names_carry_a_number() {
        assert_eq!(number("0001_init.sql"), Some(1));
        assert_eq!(number("00012_add_tags2.sql"), Some(12));
        for bad in ["1_init.sql", "0001-init.sql", "0001_Init.sql", "0001_.sql", "init.sql", "0001_init.txt"] {
            assert_eq!(number(bad), None, "{bad}");
        }
    }

    #[test]
    fn sqlite_rehearse_catches_broken_foreign_keys_and_expands_seed_clock() {
        let files = vec![
            (
                "0001_init.sql".to_string(),
                "CREATE TABLE users (id INTEGER PRIMARY KEY, created_ms INTEGER NOT NULL);
CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL REFERENCES users (id), body TEXT NOT NULL);"
                    .to_string(),
            ),
            ("0002_purge.sql".to_string(), "DELETE FROM users;".to_string()),
        ];
        let seed = "INSERT INTO users (id, created_ms) VALUES (1, :now);\nINSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'hi');";
        let mut warnings = Vec::new();
        assert!(have_schema(Database::Sqlite, &files, Some(seed), &mut warnings).is_ok());
        assert_eq!(warnings.len(), 1, "expected E208 warning for broken FK on seed rows");
        assert!(warnings[0].msg.contains("leaves a row in `notes` that points at a row of `users`"), "{}", warnings[0].msg);
    }

    #[test]
    fn sqlite_authorizer_denies_savepoints_in_migrations() {
        let mut s = SqliteScratch::new().unwrap();
        let err = s.run("SAVEPOINT sp; RELEASE sp;", true).expect_err("SAVEPOINT must be denied");
        assert!(err.msg.contains("BEGIN, COMMIT and ROLLBACK are not allowed"), "{}", err.msg);
    }

    #[test]
    fn apply_dev_sqlite_returns_none_without_kumi_meta_and_hashes_raw_schema() {
        let dir = std::env::temp_dir().join(format!("kumi-dev-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("app.db");
        let schema_crlf = "CREATE TABLE t (id INTEGER PRIMARY KEY);\r\n";
        let c = Connection::open(&db).unwrap();
        c.execute_batch(schema_crlf).unwrap();
        drop(c);
        // No kumi_meta table yet: must return None instead of silently swallowing the meta write error.
        assert_eq!(apply_dev_sqlite(&db, schema_crlf, &[]).unwrap(), None);
        // With kumi_meta installed: schema hash matches raw sha(want_schema) used by setup.rs.
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE kumi_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);").unwrap();
        drop(c);
        assert_eq!(apply_dev_sqlite(&db, schema_crlf, &[]).unwrap(), Some(0));
        let c = Connection::open(&db).unwrap();
        let stored: String = c.query_row("SELECT value FROM kumi_meta WHERE key = 'schema'", [], |r| r.get(0)).unwrap();
        assert_eq!(stored, sha(schema_crlf));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
