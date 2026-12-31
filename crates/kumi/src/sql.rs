//! L1: every query in every spec is prepared against the real schema. That yields the result
//! columns and their types, the tables each query reads and writes (from SQLite's authorizer,
//! so no SQL parser of our own), and whether it scans a whole table.
use crate::diag::Diags;
use crate::spec::{ActorRule, App, Col, Query, Returns, Spec, Ty, is_ident};
use rusqlite::Connection;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

struct TableCol {
    name: String,
    ty: Option<Ty>,
    notnull: bool,
}

#[derive(Default)]
struct Access {
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    inserts: bool,
    denied: Option<String>,
}

pub struct Describer {
    conn: Connection,
    access: Arc<Mutex<Access>>,
    tables: BTreeMap<String, Vec<TableCol>>,
    /// schema.sql, to try an index on a copy of it (`scan_fix`).
    schema: String,
}

fn decl_ty(decl: &str) -> Option<Ty> {
    let d = decl.to_ascii_uppercase();
    // SQLite keeps dates, times, UUIDs and JSON as text, and floats as REAL.
    if d == "DATE" {
        Some(Ty::Date)
    } else if d == "DATETIME" || d == "TIMESTAMP" || d == "TIMESTAMPTZ" {
        Some(Ty::DateTime)
    } else if d == "UUID" {
        Some(Ty::Uuid)
    } else if d == "JSON" || d == "JSONB" {
        Some(Ty::Json)
    } else if d.contains("BOOL") {
        Some(Ty::Bool)
    } else if d.contains("INT") {
        Some(Ty::Int)
    } else if d.contains("REAL") || d.contains("FLOA") || d.contains("DOUB") || d == "NUMERIC" || d.starts_with("NUMERIC(") || d.starts_with("DECIMAL") {
        Some(Ty::Float)
    } else if d.contains("CHAR") || d.contains("TEXT") || d.contains("CLOB") {
        Some(Ty::Text)
    } else {
        None
    }
}

/// Replace `:name` parameters with `?1`, `?2`... Returns the SQL and the names in number order.
///
/// What is rewritten is the statement, never what it quotes: string literals, quoted
/// identifiers and (on PostgreSQL) dollar-quoted strings are copied byte for byte, so
/// `replace(name, '  ', ' ')` still replaces two spaces. Outside them, runs of white space
/// become one space and comments (`-- ...`, `/* ... */`) are left out, so a `:word` in a comment
/// is not taken for a parameter.
///
/// `postgres` selects that dialect's quoting: `E'..'` strings with backslash escapes,
/// `$tag$..$tag$`, comments that nest, and array slices: inside square brackets a colon that
/// follows a value (`arr[1:n]`, `arr[lo:hi]`) separates the bounds and starts no parameter;
/// write a space or a bracket before a parameter there (`arr[1: :n]`, `arr[1:(:n)]`).
/// On SQLite `[name]` and `` `name` `` are quoted identifiers.
#[cfg(test)]
pub fn rewrite_named(sql: &str, postgres: bool) -> (String, Vec<String>) {
    let (out, order, _) = rewrite_query(sql, postgres, &|_| None);
    (out, order)
}

/// `rewrite_named` for a query with list arguments. `list` gives the item type of an argument
/// that is a list. A list is written `IN (:name)` (or `NOT IN (:name)`), and that is the one
/// place where a statement is not passed on as written, because the two databases take a list
/// differently and neither takes one for a plain `?`:
///
/// - SQLite: `IN (SELECT value FROM json_each(?1))`, the list bound as one JSON text.
/// - PostgreSQL: `= ANY(?1::bigint[])` (`<> ALL(...)` for `NOT IN`; `text[]` for texts), the
///   list bound as one array. Explicit `ANY(:name)` and `ALL(:name)` (with or without a
///   matching trailing `::<array_type>` cast before `)`) are accepted and typed cleanly.
///
/// So a list of any length is one parameter of one prepared statement. The third value names
/// the list arguments used in any other way; they are left as a plain marker.
pub fn rewrite_query(sql: &str, postgres: bool, list: &dyn Fn(&str) -> Option<Ty>) -> (String, Vec<String>, Vec<String>) {
    rewrite(sql, postgres, list, &|_| None)
}

pub fn rewrite_postgres(q: &Query) -> (String, Vec<String>, Vec<String>) {
    rewrite(&q.sql, true, &|a| list_item(q, a), &|name| {
        let (_, ty, _) = q.args.iter().find(|(a, _, opt)| a == name && *opt)?;
        Some(match ty {
            Ty::Int => "bigint",
            Ty::Bool => "boolean",
            Ty::Float => "double precision",
            Ty::Text => "text",
            Ty::Date => "date",
            Ty::DateTime => "timestamptz",
            Ty::Uuid => "uuid",
            Ty::Json => "jsonb",
            _ => return None,
        })
    })
}

fn rewrite(
    sql: &str,
    postgres: bool,
    list: &dyn Fn(&str) -> Option<Ty>,
    null_cast: &dyn Fn(&str) -> Option<&'static str>,
) -> (String, Vec<String>, Vec<String>) {
    // Record actual placeholders as we lex them. A literal (including a dollar-quoted
    // body) can itself contain text such as `?1 IS NULL` and must never be edited.
    let mut casts = Vec::new();
    let mut misused: Vec<String> = Vec::new();
    let b: Vec<char> = sql.chars().collect();
    let (mut out, mut order, mut i) = (String::new(), Vec::<String>::new(), 0);
    // White space and comments seen since the last thing that was copied.
    let mut gap = false;
    // How deep inside square brackets (PostgreSQL subscripts).
    let mut brackets = 0usize;
    let word = |c: char| c.is_alphanumeric() || c == '_';
    // Copy `b[from..to]` as it is, with one space before it when a gap came first.
    fn emit(out: &mut String, gap: &mut bool, text: &[char]) {
        if std::mem::take(gap) && !out.is_empty() {
            out.push(' ');
        }
        out.extend(text.iter());
    }
    while i < b.len() {
        let c = b[i];
        let start = i;
        if c.is_whitespace() {
            gap = true;
            i += 1;
        } else if c == '-' && b.get(i + 1) == Some(&'-') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            gap = true;
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            let mut depth = 1;
            i += 2;
            while i < b.len() && depth > 0 {
                if postgres && b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            gap = true;
        } else if c == '\'' || c == '"' || (!postgres && (c == '`' || c == '[')) {
            // A string or a quoted name: up to its closing quote, a doubled quote being part of it.
            let close = if c == '[' { ']' } else { c };
            // `E'..'` (and only that form) treats a backslash as an escape.
            let escapes = postgres && c == '\'' && i > 0 && (b[i - 1] == 'E' || b[i - 1] == 'e') && (i < 2 || !word(b[i - 2]));
            i += 1;
            while i < b.len() {
                if escapes && b[i] == '\\' {
                    i += 2;
                } else if b[i] == close {
                    i += 1;
                    if c != '[' && b.get(i) == Some(&close) {
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            i = i.min(b.len());
            emit(&mut out, &mut gap, &b[start..i]);
        } else if postgres && c == '$' && (i == 0 || !word(b[i - 1])) && dollar_tag(&b, i).is_some() {
            // `$tag$ ... $tag$`: copied whole. (`$1` is a parameter, not a tag.)
            let tag_end = dollar_tag(&b, i).unwrap_or(i);
            let tag = &b[i..=tag_end];
            let mut j = tag_end + 1;
            while j < b.len() && !b[j..].starts_with(tag) {
                j += 1;
            }
            i = (j + tag.len()).min(b.len());
            emit(&mut out, &mut gap, &b[start..i]);
        } else if c == ':' && b.get(i + 1) == Some(&':') {
            // A cast.
            i += 2;
            emit(&mut out, &mut gap, &b[start..i]);
        } else if c == ':'
            && b.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic() || *n == '_')
            && !(postgres && brackets > 0 && !gap && out.chars().last().is_some_and(|p| word(p) || p == ')' || p == ']' || p == '\'' || p == '"'))
        {
            let st = i + 1;
            i = st;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            let name: String = b[st..i].iter().collect();
            let item = list(&name);
            let n = match order.iter().position(|x| *x == name) {
                Some(p) => p + 1,
                None => {
                    order.push(name.clone());
                    order.len()
                }
            };
            let mut marker = format!("?{n}");
            if let Some(item) = item {
                // `IN (` before it and `)` after it, however they are spaced.
                let before = out.trim_end().strip_suffix('(').map(str::trim_end);
                let keyword = |kw: &str| {
                    before.filter(|o| {
                        let at = o.len().saturating_sub(kw.len());
                        o.get(at..).is_some_and(|tail| tail.eq_ignore_ascii_case(kw)) && !o[..at].chars().last().is_some_and(word)
                    })
                };
                let array = || match item {
                    Ty::Int => format!("?{n}::bigint[]"),
                    Ty::Uuid => format!("?{n}::uuid[]"),
                    _ => format!("?{n}::text[]"),
                };
                let closed = b[i..].iter().find(|c| !c.is_whitespace()) == Some(&')');
                let has_cast = postgres && !closed && matching_pg_array_cast(&b[i..], item);
                let ok_end = closed || has_cast;
                match keyword("in") {
                    None if postgres && ok_end && (keyword("any").is_some() || keyword("all").is_some()) => {
                        if !has_cast {
                            marker = array();
                        }
                    }
                    Some(_) if closed && !postgres => marker = format!("SELECT value FROM json_each(?{n})"),
                    Some(o) if ok_end => {
                        let head = o[..o.len() - 2].trim_end();
                        let not = head.len() >= 3
                            && head.is_char_boundary(head.len() - 3)
                            && head[head.len() - 3..].eq_ignore_ascii_case("not")
                            && !head[..head.len() - 3].chars().last().is_some_and(word);
                        let keep = if not { head[..head.len() - 3].trim_end().len() } else { head.len() };
                        out.truncate(keep);
                        out.push_str(if not { " <> ALL(" } else { " = ANY(" });
                        gap = false;
                        if !has_cast {
                            marker = array();
                        }
                    }
                    _ => {
                        if !misused.contains(&name) {
                            misused.push(name);
                        }
                    }
                }
            } else if postgres && let Some(ty) = null_cast(&name) {
                casts.push((out.len() + usize::from(gap && !out.is_empty()) + marker.len(), ty));
            }
            let marker: Vec<char> = marker.chars().collect();
            emit(&mut out, &mut gap, &marker);
        } else {
            if postgres && c == '[' {
                brackets += 1;
            } else if postgres && c == ']' {
                brackets = brackets.saturating_sub(1);
            }
            i += 1;
            emit(&mut out, &mut gap, &b[start..i]);
        }
    }
    // PostgreSQL has no type context for a bare parameter in an IS NULL
    // test. Cast just that occurrence, after whitespace and comments were folded.
    for (end, ty) in casts.into_iter().rev() {
        let tail = &out[end..];
        if [" IS NULL", " IS NOT NULL"]
            .iter()
            .any(|prefix| tail.get(..prefix.len()).is_some_and(|s| s.eq_ignore_ascii_case(prefix)) && !tail[prefix.len()..].chars().next().is_some_and(word))
        {
            out.insert_str(end, &format!("::{ty}"));
        }
    }
    (out, order, misused)
}

/// True when `tail` (immediately after `:list_arg`) is a PostgreSQL cast matching `item`'s
/// array type followed directly by `)` (e.g. `::bigint[])` or `::text[] )`).
fn matching_pg_array_cast(tail: &[char], item: Ty) -> bool {
    let mut j = 0;
    while tail.get(j).is_some_and(|c| c.is_whitespace()) {
        j += 1;
    }
    if tail.get(j..j + 2) != Some(&[':', ':']) {
        return false;
    }
    j += 2;
    let Some(close) = tail[j..].iter().position(|&c| c == ')') else {
        return false;
    };
    let raw: String = tail[j..j + close].iter().collect();
    let norm = raw.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    let norm = norm.replace(" [", "[").replace("[ ", "[").replace(" ]", "]");
    match item {
        Ty::Int => matches!(norm.as_str(), "bigint[]" | "int8[]" | "integer[]" | "int[]" | "int4[]" | "smallint[]" | "int2[]"),
        Ty::Uuid => matches!(norm.as_str(), "uuid[]"),
        _ => matches!(norm.as_str(), "text[]" | "varchar[]" | "character varying[]" | "bpchar[]" | "char[]" | "citext[]"),
    }
}

/// When `b[at]` is the `$` that opens a dollar-quote tag (`$$` or `$name$`): where its closing
/// `$` is. A tag is empty or an identifier that does not start with a digit.
fn dollar_tag(b: &[char], at: usize) -> Option<usize> {
    let mut j = at + 1;
    if b.get(j).is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    while b.get(j).is_some_and(|c| c.is_alphanumeric() || *c == '_') {
        j += 1;
    }
    (b.get(j) == Some(&'$')).then_some(j)
}

/// True when the statement holds an outer join: `LEFT`, `RIGHT`, `FULL` or `OUTER` as a word of
/// its own, outside strings and quoted names. Then any column may come back NULL.
pub fn has_outer_join(positional: &str) -> bool {
    let b: Vec<char> = positional.chars().collect();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '\'' || c == '"' || c == '`' {
            i += 1;
            while i < b.len() && b[i] != c {
                i += 1;
            }
            i += 1;
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            let w: String = b[start..i].iter().collect::<String>().to_ascii_uppercase();
            if matches!(w.as_str(), "LEFT" | "RIGHT" | "FULL" | "OUTER") && !b[i..].iter().find(|c| !c.is_whitespace()).is_some_and(|c| *c == '(') {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

/// The item type of the argument `name` of `q` when it is a list.
pub fn list_item(q: &Query, name: &str) -> Option<Ty> {
    q.args.iter().find(|(a, _, _)| a == name && q.lists.contains(a)).map(|(_, ty, _)| *ty)
}

/// Report the list arguments a statement uses in a way no database takes. True when there are any.
pub fn list_misused(ctx: &str, misused: &[String], file: &str, d: &mut Diags) -> bool {
    for a in misused {
        d.fix(
            "E120",
            file,
            format!("{ctx}: the list argument :{a} is used outside `IN (:{a})`"),
            format!("a list argument can only be written as `column IN (:{a})` or `column NOT IN (:{a})` (PostgreSQL also accepts `column = ANY(:{a})` or `column <> ALL(:{a})`); for one value declare {a} = \"int\" or \"text\""),
        );
    }
    !misused.is_empty()
}

/// What SQLite says about a file of statements that does not run, with the one statement
/// it stopped at. SQLite's own text carries everything from that statement to the end of
/// the file, which for a schema is most of the file.
pub fn batch_error(e: &rusqlite::Error) -> String {
    let rusqlite::Error::SqlInputError { msg, sql, .. } = e else { return e.to_string() };
    // The statement ends at the first `;` that is not inside a quoted text or a comment.
    let (mut end, mut quoted, mut comment) = (sql.len(), false, false);
    let bytes = sql.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'\n' => comment = false,
            _ if comment => {}
            b'\'' => quoted = !quoted,
            b'-' if !quoted && bytes.get(i + 1) == Some(&b'-') => comment = true,
            b';' if !quoted => {
                end = i;
                break;
            }
            _ => {}
        }
    }
    let lines: Vec<&str> = sql[..end].lines().map(|l| l.split("--").next().unwrap_or("").trim()).filter(|l| !l.is_empty()).collect();
    let mut statement: String = lines.join(" ").chars().take(200).collect();
    if lines.join(" ").chars().count() > 200 {
        statement.push('…');
    }
    format!("{msg} in the statement `{statement}`")
}

/// The fix for a UNION whose ORDER BY names no column of the result, on both databases.
pub const UNION_ORDER: &str = "after a UNION, ORDER BY takes a column of the result: its number (`ORDER BY 1 DESC`), or the name the first SELECT gives it (`invoices.id AS id`). Two queries, chosen between in body.rs, need no UNION";

/// Whether a query with a `LIMIT` stops reading after that many rows: it walks one table in the
/// order it returns it, reads its other tables by primary key (a row's owner, which is there) or
/// by `LEFT JOIN`, and nothing in it (a condition, a group, a sort, an `OFFSET`, a second
/// `SELECT`) needs rows it does not return. Not told apart: a reference that is NULL in most rows,
/// whose inner join leaves those out. The same rule for PostgreSQL's plans is `pg::ends_at_limit`.
fn ends_at_limit(words: &[String], steps: &[String]) -> bool {
    const READS_ON: &[&str] = &[
        "WHERE",
        "AND",
        "OR",
        "OFFSET",
        "GROUP",
        "HAVING",
        "DISTINCT",
        "OVER",
        "UNION",
        "INTERSECT",
        "EXCEPT",
        "WITH",
        "COUNT",
        "SUM",
        "TOTAL",
        "AVG",
        "MIN",
        "MAX",
        "GROUP_CONCAT",
        "STRING_AGG",
        "JSON_GROUP_ARRAY",
        "JSON_GROUP_OBJECT",
        "JSONB_GROUP_ARRAY",
        "JSONB_GROUP_OBJECT",
    ];
    let has = |w: &str| words.iter().filter(|x| x.eq_ignore_ascii_case(w)).count();
    has("SELECT") == 1
        && !READS_ON.iter().any(|w| has(w) > 0)
        && steps.first().is_some_and(|s| s.starts_with("SCAN "))
        && steps[1..].iter().all(|s| s.starts_with("SEARCH ") && (s.contains(" PRIMARY KEY (") || s.ends_with(" LEFT-JOIN") && !s.contains(" AUTOMATIC ")))
}

impl Describer {
    pub fn new(schema: &str) -> Result<Describer, String> {
        let mut conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        // Foreign keys stay off here: with them on, SQLite reports the parent-table lookups of
        // every INSERT as reads, and those are the database's business, not the script's.
        conn.execute_batch("PRAGMA foreign_keys=OFF;").map_err(|e| e.to_string())?;
        // The server's connections run every statement with the plan it has before any value
        // is bound (`kumi_rt::sqlite`, the query planner stability guarantee). Scans are
        // judged here under the same setting, so the plan that is looked at is the one that runs.
        conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true).map_err(|e| e.to_string())?;
        conn.execute_batch(&kumi_rt::sysschema::system_schema(kumi_rt::db::Dialect::Sqlite)).map_err(|e| e.to_string())?;
        conn.execute_batch(schema).map_err(|e| batch_error(&e))?;
        let mut tables = BTreeMap::new();
        let names: Vec<String> = {
            let mut st =
                conn.prepare("SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'").map_err(|e| e.to_string())?;
            let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
            rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
        };
        for name in names {
            let quoted = name.replace('\'', "''");
            // A primary key is never NULL in a `WITHOUT ROWID` table. In a rowid table SQLite
            // lets any primary key but the rowid take NULL unless it says `NOT NULL`: a
            // `TEXT PRIMARY KEY` is nullable. One of an integer type is read as plain, as an
            // app that runs on both databases writes `BIGINT PRIMARY KEY` for its ids.
            let without_rowid: bool =
                conn.query_row(&format!("SELECT wr FROM pragma_table_list('{quoted}')"), [], |r| r.get::<_, i64>(0)).map(|wr| wr != 0).unwrap_or(false);
            let mut st = conn.prepare(&format!("SELECT name, type, \"notnull\", pk FROM pragma_table_info('{quoted}')")).map_err(|e| e.to_string())?;
            let cols = st
                .query_map([], |r| {
                    let (n, t, nn, pk): (String, String, i64, i64) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                    let ty = decl_ty(&t);
                    Ok(TableCol { name: n, ty, notnull: nn != 0 || (pk != 0 && (without_rowid || ty == Some(Ty::Int))) })
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            tables.insert(name, cols);
        }
        let access: Arc<Mutex<Access>> = Arc::default();
        let log = access.clone();
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            let mut a = log.lock().unwrap();
            match ctx.action {
                AuthAction::Read { table_name, .. } => {
                    if !table_name.starts_with("sqlite_") {
                        a.reads.insert(table_name.to_string());
                    }
                }
                AuthAction::Insert { table_name } => {
                    a.inserts = true;
                    a.writes.insert(table_name.to_string());
                }
                AuthAction::Update { table_name, .. } | AuthAction::Delete { table_name } => {
                    a.writes.insert(table_name.to_string());
                }
                AuthAction::Select | AuthAction::Function { .. } | AuthAction::Recursive => {}
                other => {
                    a.denied = Some(format!("{other:?}").split([' ', '{']).next().unwrap_or("statement").to_string());
                    return Authorization::Deny;
                }
            }
            Authorization::Allow
        }))
        .map_err(|e| e.to_string())?;
        Ok(Describer { conn, access, tables, schema: schema.to_string() })
    }

    /// What to write for a query that reads every row of `table`: the index that stops it,
    /// tried on a copy of the schema before it is named, or that no index would.
    fn scan_fix(&self, positional: &str, table: &str, shown: &str, ctx: &str) -> String {
        let allow = format!("set allow_scan = true under {ctx}");
        let cols = self.condition_columns(positional, table);
        let mut tries: Vec<Vec<String>> = Vec::new();
        if cols.len() > 1 {
            tries.push(cols.clone());
        }
        tries.extend(cols.iter().map(|c| vec![c.clone()]));
        for cols in &tries {
            let index = format!("CREATE INDEX {table}_{} ON {table} ({});", cols.join("_"), cols.join(", "));
            if self.index_stops_scan(&index, positional, shown) {
                return format!(
                    "add to schema.sql: {index} (tried: with it this query no longer reads every row; an app with a migrations/ folder then needs `kumi migrate new <name>`). Or {allow} if `{table}` stays small"
                );
            }
        }
        let why = if cols.is_empty() {
            format!("the query has no WHERE or JOIN condition on a column of `{table}`, so no index lets it skip rows")
        } else {
            format!("an index on {} was tried and the query still reads every row", cols.join(", "))
        };
        let or = if Describer::words(positional).iter().any(|w| w.eq_ignore_ascii_case("LIMIT")) {
            // It has a LIMIT already: what keeps that from ending the read, and the usual way out.
            format!(
                "The LIMIT does not end the read: a condition no index serves, a UNION or a sort reads on past it. When some callers see every row and others only their own, write one query for each and choose in body.rs: WHERE owner_id = :owner_id for these, and for those no WHERE at all (ORDER BY {table}.<primary key> DESC LIMIT :limit alone reads no more than it returns)"
            )
        } else {
            format!(
                "Otherwise narrow it with a WHERE on a column that has an index, for example the caller's own rows (owner_id = :owner_id), or read only the newest rows: ORDER BY {table}.<primary key or an indexed column> DESC LIMIT :limit"
            )
        };
        format!("{why}. If reading the whole table is what this query is for (a list of everything, a table that stays small), {allow}. {or}")
    }

    /// The words of a statement (names, with their dots), outside string literals.
    fn words(sql: &str) -> Vec<String> {
        let mut words: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut quote = false;
        for c in sql.chars() {
            if quote {
                quote = c != '\'';
            } else if c == '\'' {
                quote = true;
            } else if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '"' {
                cur.push(c);
            } else if !cur.is_empty() {
                words.push(std::mem::take(&mut cur).replace('"', ""));
            }
        }
        if !cur.is_empty() {
            words.push(cur.replace('"', ""));
        }
        words
    }

    /// Which names stand for which of the app's tables in a statement: each table it names,
    /// and the alias it gives it (`FROM invoices i`, `JOIN lines AS l`).
    fn aliases(&self, words: &[String]) -> BTreeMap<String, String> {
        const NOT_AN_ALIAS: &[&str] = &[
            "WHERE", "JOIN", "LEFT", "RIGHT", "INNER", "OUTER", "CROSS", "FULL", "ON", "ORDER", "GROUP", "LIMIT", "SET", "USING", "UNION", "HAVING", "NATURAL",
            "VALUES", "INDEXED", "NOT",
        ];
        let mut alias: BTreeMap<String, String> = BTreeMap::new();
        for (i, w) in words.iter().enumerate() {
            if !matches!(w.to_ascii_uppercase().as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO") {
                continue;
            }
            let Some(t) = words.get(i + 1).filter(|t| self.tables.contains_key(t.as_str())) else { continue };
            alias.insert(t.clone(), t.clone());
            let mut next = words.get(i + 2);
            if next.is_some_and(|n| n.eq_ignore_ascii_case("AS")) {
                next = words.get(i + 3);
            }
            if let Some(a) = next.filter(|a| !NOT_AN_ALIAS.contains(&a.to_ascii_uppercase().as_str()) && !a.contains('.')) {
                alias.insert(a.clone(), t.clone());
            }
        }
        alias
    }

    /// Columns of `table` that the statement compares in a WHERE or ON clause, in the order
    /// they appear. A guess from the words of the SQL: what comes of it is tried before it is told.
    fn condition_columns(&self, sql: &str, table: &str) -> Vec<String> {
        let Some(own) = self.tables.get(table) else { return Vec::new() };
        let words = Describer::words(sql);
        let alias = self.aliases(&words);
        let others = alias.values().filter(|t| t.as_str() != table).count();
        let key = |w: &str| w.to_ascii_uppercase();
        let mut out: Vec<String> = Vec::new();
        let mut in_condition = false;
        for w in &words {
            match key(w).as_str() {
                "WHERE" | "ON" => in_condition = true,
                "ORDER" | "GROUP" | "LIMIT" | "SELECT" | "FROM" | "JOIN" | "SET" | "HAVING" => in_condition = false,
                _ if in_condition => {
                    let col = match w.split_once('.') {
                        Some((a, c)) if alias.get(a).is_some_and(|t| t == table) => c,
                        Some(_) => continue,
                        // A bare name: this table's when no other table of the query has it.
                        None if others == 0
                            || !self.tables.iter().any(|(t, cols)| t != table && alias.values().any(|x| x == t) && cols.iter().any(|x| &x.name == w)) =>
                        {
                            w.as_str()
                        }
                        None => continue,
                    };
                    if own.iter().any(|x| x.name == col) && !out.iter().any(|x| x == col) {
                        out.push(col.to_string());
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Whether the query stops reading every row of the table the plan calls `table` (its
    /// name or its alias) once `index` exists: asked of a copy of the schema, so the answer
    /// is the planner's and not a guess.
    fn index_stops_scan(&self, index: &str, positional: &str, table: &str) -> bool {
        let Ok(conn) = Connection::open_in_memory() else { return false };
        // The same planner setting as the check itself and the server: an index that only helps
        // once a value is bound (`LIKE :pattern`) must not be named as the fix.
        if conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true).is_err() {
            return false;
        }
        if conn.execute_batch(&kumi_rt::sysschema::system_schema(kumi_rt::db::Dialect::Sqlite)).is_err()
            || conn.execute_batch(&self.schema).is_err()
            || conn.execute_batch(index).is_err()
        {
            return false;
        }
        let Ok(mut plan) = conn.prepare(&format!("EXPLAIN QUERY PLAN {positional}")) else { return false };
        let mut rows = plan.raw_query();
        while let Ok(Some(r)) = rows.next() {
            let detail: String = r.get(3).unwrap_or_default();
            if detail.strip_prefix("SCAN ").is_some_and(|rest| rest.split_whitespace().next() == Some(table)) {
                return false;
            }
        }
        true
    }

    /// A table's name as the schema writes it and its columns in order, found without regard to capitals.
    fn table_cols(&self, name: &str) -> Option<(String, Vec<String>)> {
        let (t, cols) = self.tables.iter().find(|(t, _)| t.eq_ignore_ascii_case(name))?;
        Some((t.clone(), cols.iter().map(|c| c.name.clone()).collect()))
    }

    pub fn has_column(&self, table: &str, col: &str) -> bool {
        self.tables.get(table).is_some_and(|c| c.iter().any(|x| x.name == col))
    }

    /// A check query (invariant, example db check): read-only, one integer column.
    pub fn check_select(&self, sql: &str) -> Result<(), String> {
        *self.access.lock().unwrap() = Access::default();
        let st = self.conn.prepare(sql).map_err(|e| e.to_string())?;
        if !st.readonly() {
            return Err("must be a SELECT".into());
        }
        if st.column_count() != 1 {
            return Err("must return exactly one column".into());
        }
        if st.parameter_count() != 0 {
            return Err("takes no parameters".into());
        }
        Ok(())
    }

    fn describe(&self, q: &mut Query, file: &str, d: &mut Diags) {
        let ctx = q.diag_ctx();
        let (positional, order, misused) = rewrite_query(&q.sql, false, &|a| list_item(q, a));
        if list_misused(&ctx, &misused, file, d) {
            return;
        }
        for (a, _, _) in &q.args {
            if !order.contains(a) {
                d.fix(
                    "E102",
                    file,
                    format!("{ctx}: argument `{a}` is declared but the SQL never uses :{a}"),
                    format!("remove `{a}` from args, or use :{a} in the SQL"),
                );
            }
        }
        for o in &order {
            if !q.args.iter().any(|(a, _, _)| a == o) {
                d.fix("E102", file, format!("{ctx}: the SQL uses :{o}, which is not declared"), format!("add {o} = \"int\" (or \"text\", \"bool\") to args"));
            }
        }
        *self.access.lock().unwrap() = Access::default();
        let st = match self.conn.prepare(&positional) {
            Ok(st) => st,
            Err(e) => {
                let denied = self.access.lock().unwrap().denied.take();
                match denied {
                    Some(what) => d.fix(
                        "E101",
                        file,
                        format!("{ctx}: {what} is not allowed in a script query"),
                        "queries may only SELECT, INSERT, UPDATE and DELETE; schema changes belong in schema.sql",
                    ),
                    None => {
                        let msg = e.to_string().replace('\n', " ");
                        // For a wrong column or table name, list what exists.
                        let lower = positional.to_ascii_lowercase();
                        let mentioned: Vec<String> = self
                            .tables
                            .iter()
                            .filter(|(t, _)| lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| w == t.as_str()))
                            .map(|(t, cols)| format!("{t}({})", cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")))
                            .collect();
                        if msg.contains("no such column") && !mentioned.is_empty() {
                            d.fix("E101", file, format!("{ctx}: {msg}"), format!("columns: {}", mentioned.join("; ")));
                        } else if msg.contains("no such table") {
                            d.fix(
                                "E101",
                                file,
                                format!("{ctx}: {msg}"),
                                format!("tables: {}", self.tables.keys().filter(|t| !t.starts_with("kumi_")).cloned().collect::<Vec<_>>().join(", ")),
                            );
                        } else if msg.contains("ORDER BY term does not match") {
                            d.fix("E101", file, format!("{ctx}: {msg}"), UNION_ORDER);
                        } else if msg.contains("ambiguous column name") {
                            d.fix(
                                "E101",
                                file,
                                format!("{ctx}: {msg}"),
                                "two tables of the query have a column of that name: write it with its table, `invoices.id`, wherever the query uses it",
                            );
                        } else if msg.contains("syntax error") || msg.contains("unrecognized token") || msg.contains("incomplete input") {
                            let up = positional.trim_start().to_ascii_uppercase();
                            if up.starts_with("REFRESH MATERIALIZED VIEW") {
                                d.fix(
                                    "E101",
                                    file,
                                    format!("{ctx}: REFRESH MATERIALIZED VIEW is not supported on SQLite"),
                                    "materialized views and REFRESH MATERIALIZED VIEW require PostgreSQL (`database = \"postgres\"` in kumi.toml)",
                                );
                            } else {
                                d.fix(
                                    "E101",
                                    file,
                                    format!("{ctx}: {msg}"),
                                    "the statement does not parse as SQLite, which is this app's database: correct it at the place the message names. One statement per query, no semicolon in the middle; a parameter is written :name and listed under args; PostgreSQL's `::type`, `ILIKE` and `$1` are not SQLite (`CAST(x AS INTEGER)`, `LIKE`, `:name`)",
                                );
                            }
                        } else if msg.contains("no such column") {
                            d.fix(
                                "E101",
                                file,
                                format!("{ctx}: {msg}"),
                                "use a column that schema.sql has (a name in double quotes that is no column is read as that too: text goes in single quotes)",
                            );
                        } else {
                            d.fix("E101", file, format!("{ctx}: {msg}"), "correct the SQL of this query: it is prepared against schema.sql exactly as written");
                        }
                    }
                }
                return;
            }
        };
        let mut access = std::mem::take(&mut *self.access.lock().unwrap());
        // SQLite reports a name defined by `WITH` like a table. It is not one of the database's.
        access.reads.retain(|t| self.tables.contains_key(t));
        for t in access.reads.iter().chain(&access.writes) {
            if t.starts_with("kumi_") {
                d.fix("E104", file, format!("{ctx}: table `{t}` belongs to the runtime"), "use cx.mail and cx.jobs instead of touching kumi_ tables");
            }
        }
        let outer = has_outer_join(&positional);
        let mut cols = Vec::new();
        let mut seen = BTreeSet::new();
        let metas: Vec<_> = st.columns_with_metadata().collect();
        let expressions = std::cell::LazyCell::new(|| coalesced(&positional));
        let inferred = |name: &str| -> Option<Ty> {
            if expressions.is_empty() {
                return None;
            }
            let (qualifier, col, ty) = expressions.get(&name.to_ascii_lowercase())?;
            let aliases = self.aliases(&Self::words(&positional));
            let table = qualifier.as_ref().map(|t| aliases.get(t).unwrap_or(t));
            let mut candidates = access
                .reads
                .iter()
                .filter(|t| table.is_none_or(|name| name.eq_ignore_ascii_case(t)))
                .filter_map(|t| self.tables.get(t)?.iter().find(|c| c.name.eq_ignore_ascii_case(col)));
            let first = candidates.next()?;
            (first.ty == Some(*ty) && candidates.next().is_none()).then_some(*ty)
        };
        let sides = if outer { join_sides(&positional, metas.len(), &|t| self.table_cols(t)) } else { None };
        for (i, m) in metas.iter().enumerate() {
            let name = m.name().to_string();
            if matches!(q.returns, Returns::Scalar(..) | Returns::Id) {
                seen.insert(name);
                continue;
            }
            if !is_ident(&name) {
                d.fix("E109", file, format!("{ctx}: result column `{name}` needs a plain name"), "give it an alias: ... AS total");
                continue;
            }
            if !seen.insert(name.clone()) {
                d.fix("E109", file, format!("{ctx}: two result columns are named `{name}`"), "give one of them an alias with AS");
                continue;
            }
            let origin = m.table_name().zip(m.origin_name()).and_then(|(t, c)| self.tables.get(t)?.iter().find(|x| x.name == c));
            let col = match (q.cols_override.get(&name), origin) {
                (Some((ty, opt)), _) => Col { name, ty: *ty, nullable: *opt },
                (None, Some(tc)) => match tc.ty {
                    Some(ty) => Col { name, ty, nullable: !tc.notnull || join_nullable(sides.as_deref(), i, m.table_name(), outer) },
                    None => {
                        d.fix(
                            "E103",
                            file,
                            format!("{ctx}: column `{name}` has a type Kumi does not support"),
                            "supported column types are INTEGER, TEXT, BOOLEAN, DATE and DATETIME; cast it in SQL and declare it under cols",
                        );
                        continue;
                    }
                },
                (None, None) if let Some(ty) = inferred(&name) => Col { name, ty, nullable: false },
                (None, None) => {
                    d.fix(
                        "E103",
                        file,
                        format!("{ctx}: result column `{name}` is computed, so its type must be declared"),
                        format!("add cols = {{ {name} = \"int\" }} (or \"text\", \"bool\", \"date\", \"datetime\"; add ? if it can be NULL)"),
                    );
                    continue;
                }
            };
            cols.push(col);
        }
        for k in q.cols_override.keys() {
            if !seen.contains(k) {
                d.fix(
                    "E103",
                    file,
                    format!("{ctx}: cols names `{k}`, which the query does not return"),
                    format!("remove `{k}` from `cols`, or alias a selected column `AS {k}` in the SQL"),
                );
            }
        }
        let n = metas.len();
        match &q.returns {
            Returns::Exec if n > 0 => {
                d.fix("E107", file, format!("{ctx}: returns no rows, but the SQL selects columns"), "use returns = \"one\", \"one?\" or \"many\"");
            }
            Returns::Id if !access.inserts => {
                d.fix("E107", file, format!("{ctx}: returns = \"id\" needs an INSERT"), "use returns = \"exec\" for UPDATE and DELETE")
            }
            Returns::Id if n > 1 => {
                d.fix(
                    "E107",
                    file,
                    format!("{ctx}: returns = \"id\" expects no columns or a single integer RETURNING column, this returns {n}"),
                    "use `RETURNING id` (one integer column), omit RETURNING, or use returns = \"one\" for multiple columns",
                );
            }
            Returns::Id if n == 1 => {
                let m = &metas[0];
                let name = m.name();
                let col_ty = m
                    .table_name()
                    .zip(m.origin_name())
                    .and_then(|(t, c)| self.tables.get(t)?.iter().find(|x| x.name == c))
                    .or_else(|| access.writes.iter().filter_map(|t| self.tables.get(t)?.iter().find(|x| x.name.eq_ignore_ascii_case(name))).next())
                    .and_then(|c| c.ty);
                if let Some(ty) = col_ty
                    && ty != Ty::Int
                {
                    d.fix(
                        "E107",
                        file,
                        format!("{ctx}: returns = \"id\", but the RETURNING column `{name}` is not an integer"),
                        "put the integer id column in RETURNING id, or omit RETURNING",
                    );
                }
            }
            Returns::One | Returns::OneOpt | Returns::Many if n == 0 => {
                d.fix("E107", file, format!("{ctx}: the SQL returns no columns"), "use returns = \"exec\" (rows affected) or \"id\" (new row id)");
            }
            Returns::Scalar(_, optional) if n != 1 => d.fix(
                "E107",
                file,
                format!("{ctx}: a scalar query must return exactly one column, this returns {n}"),
                format!(
                    "for a row of several columns write returns = \"{}\" (\"many\" for a list of them), or select one column",
                    if *optional { "one?" } else { "one" }
                ),
            ),
            _ => {}
        }
        drop(metas);
        drop(st);
        if !q.allow_scan
            && let Ok(mut plan) = self.conn.prepare(&format!("EXPLAIN QUERY PLAN {positional}"))
        {
            let mut steps: Vec<String> = Vec::new();
            let mut rows = plan.raw_query();
            while let Ok(Some(r)) = rows.next() {
                steps.push(r.get(3).unwrap_or_default());
            }
            let words = Describer::words(&positional);
            let mut reported = BTreeSet::new();
            for detail in &steps {
                // A virtual table answers through an index of its own choosing, which the plan
                // names after a colon: a full-text table asked with MATCH says `INDEX 0:M1`,
                // and the same table read whole says `INDEX 0:` with nothing after it. Only
                // the second reads every row.
                // Also, a "latest N" query (`ORDER BY <indexed_col> DESC LIMIT n`) walks at most
                // `n` entries of the index (`SCAN table USING [COVERING] INDEX ...` + `LIMIT`).
                // The newest rows by primary key (`ORDER BY id DESC LIMIT n`) are read off the end
                // of the table itself, which the plan calls a plain `SCAN`.
                let has_limit = words.iter().any(|w| w.eq_ignore_ascii_case("LIMIT"));
                let indexed_limit = has_limit && (detail.contains(" USING INDEX ") || detail.contains(" USING COVERING INDEX "));
                let narrowed = indexed_limit
                    || has_limit && ends_at_limit(&words, &steps)
                    || detail
                        .split_once(" VIRTUAL TABLE INDEX ")
                        .is_some_and(|(_, index)| index.split_once(':').is_some_and(|(_, how)| !how.trim().is_empty()));
                if let Some(rest) = detail.strip_prefix("SCAN ").filter(|_| !narrowed) {
                    // The plan names a table by its alias where the query gives it one.
                    let shown = rest.split_whitespace().next().unwrap_or("");
                    let aliases = self.aliases(&words);
                    let table = if self.tables.contains_key(shown) { shown } else { aliases.get(shown).map_or("", |t| t.as_str()) };
                    if self.tables.contains_key(table) && reported.insert(detail) {
                        d.fix("E106", file, format!("{ctx}: reads every row of `{table}` ({detail})"), self.scan_fix(&positional, table, shown, &ctx));
                    }
                }
            }
        }
        q.positional = positional;
        q.order = order;
        q.cols = cols;
        q.reads = access.reads;
        q.writes = access.writes;
    }

    fn check_spec(&self, s: &mut Spec, d: &mut Diags) {
        let file = s.file.clone();
        let (mut reads, mut writes) = (BTreeSet::new(), BTreeSet::new());
        let before = d.list.len();
        for q in &mut s.queries {
            self.describe(q, &file, d);
            crate::spec::check_page_write_sql(s.kind, q, &file, d);
            reads.extend(q.reads.iter().cloned());
            writes.extend(q.writes.iter().cloned());
        }
        let by = |t: &str, write: bool| {
            s.queries.iter().find(|q| if write { q.writes.contains(t) } else { q.reads.contains(t) }).map(|q| q.name.clone()).unwrap_or_default()
        };
        for t in &writes {
            if !s.writes.contains(t) {
                d.fix(
                    "E104",
                    &file,
                    format!("[query.{}] writes table `{t}`, which effects.write does not declare", by(t, true)),
                    format!("add \"{t}\" to effects.write"),
                );
            }
        }
        for t in &reads {
            // A table the script writes may also be read: one entry under write covers both.
            if !s.reads.contains(t) && !s.writes.contains(t) && !writes.contains(t) {
                d.fix(
                    "E104",
                    &file,
                    format!("[query.{}] reads table `{t}`, which effects.read does not declare", by(t, false)),
                    format!("add \"{t}\" to effects.read"),
                );
            }
        }
        // A query that does not prepare has unknown effects, so "declared but unused" would be a guess.
        if !d.list[before..].iter().any(|x| x.code == "E101") {
            for t in &s.writes {
                if !writes.contains(t) {
                    d.fix("E105", &file, format!("effects.write declares `{t}`, but no query writes it"), format!("remove \"{t}\" from effects.write"));
                }
            }
            for t in &s.reads {
                if !reads.contains(t) && !writes.contains(t) {
                    d.fix("E105", &file, format!("effects.read declares `{t}`, but no query reads it"), format!("remove \"{t}\" from effects.read"));
                }
            }
        }
        for inv in &s.invariants {
            if let Err(e) = self.check_select(&inv.sql) {
                d.err("E110", &file, format!("invariant `{}`: {e}", inv.name));
            }
        }
        for ex in &s.examples {
            for (sql, _) in &ex.db {
                if let Err(e) = self.check_select(sql) {
                    d.err("E110", &file, format!("example `{}`: db check `{sql}`: {e}", ex.name));
                }
            }
            for (sql, _) in &ex.db_rows {
                if let Err(e) = self.check_select(&crate::codegen::rows_of(sql)) {
                    d.err("E110", &file, format!("example `{}`: db check `{sql}` (counted as rows): {e}", ex.name));
                }
            }
        }
        if s.live && s.watch.is_empty() {
            s.watch = reads.iter().map(|t| crate::spec::Watch { table: t.clone(), key: None }).collect();
        }
        // What a query that does not prepare reads is not known, so "does not read" would be a guess.
        let unknown = d.list[before..].iter().any(|x| x.code == "E101");
        for w in &s.watch {
            if !reads.contains(&w.table) {
                if unknown {
                    continue;
                }
                d.fix(
                    "E017",
                    &file,
                    format!("watch names table `{}`, which this page does not read", w.table),
                    format!("tables this page reads: {}", reads.iter().cloned().collect::<Vec<_>>().join(", ")),
                );
            } else if let Some((col, _)) = &w.key
                && !self.has_column(&w.table, col)
            {
                let cols: Vec<&str> = self.tables.get(&w.table).map(|c| c.iter().map(|x| x.name.as_str()).collect()).unwrap_or_default();
                d.fix(
                    "E017",
                    &file,
                    format!("watch names column `{}.{col}`, which does not exist", w.table),
                    format!("columns of {}: {}", w.table, cols.join(", ")),
                );
            }
        }
        if !s.watch.is_empty() {
            s.live = true;
        }
        let _ = ActorRule::Public;
    }
}

// ---------------------------------------------------------------------------------------
// Which side of an outer join each result column comes from
// ---------------------------------------------------------------------------------------

/// Where a result column comes from, as the FROM clause says: the base table it traces to
/// (through subqueries and `WITH`), and whether a join can leave it NULL (it sits on the
/// nullable side of a `LEFT`, `RIGHT` or `FULL` join, here or inside a subquery).
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub nullable: bool,
    pub table: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// A name or keyword, without its quotes.
    Word(String),
    /// A string literal.
    Str,
    /// `(`, `)`, `,`, `.` or `*`.
    P(char),
    Other,
}

/// Only infer a direct column with a non-null literal of the same type. Never
/// infer through a compound SELECT or a larger expression containing COALESCE.
pub fn coalesced(sql: &str) -> BTreeMap<String, (Option<String>, String, Ty)> {
    let mut out = BTreeMap::new();
    if !sql.as_bytes().windows(8).any(|s| s.eq_ignore_ascii_case(b"coalesce")) {
        return out;
    }
    let Some(t) = tokens(sql) else { return out };
    let top = top_level(&t);
    if !kw(t.first(), "SELECT") || top.iter().any(|&i| ["UNION", "INTERSECT", "EXCEPT"].iter().any(|word| kw(t.get(i), word))) {
        return out;
    }
    let mut start = 1;
    for end in top.into_iter().filter(|&i| t[i] == Tok::P(',') || kw(t.get(i), "FROM")) {
        let item = &t[start..end];
        if let [func, Tok::P('('), arg @ .., Tok::P(','), lit, Tok::P(')'), as_kw, Tok::Word(alias)] = item
            && kw(Some(func), "COALESCE")
            && kw(Some(as_kw), "AS")
        {
            let col = match arg {
                [Tok::Word(name)] => Some((None, name)),
                [Tok::Word(table), Tok::P('.'), Tok::Word(name)] => Some((Some(table.clone()), name)),
                _ => None,
            };
            let ty = match lit {
                Tok::Str => Some(Ty::Text),
                Tok::Word(x) if x.eq_ignore_ascii_case("false") || x.eq_ignore_ascii_case("true") => Some(Ty::Bool),
                _ => None,
            };
            if let (Some((table, name)), Some(ty)) = (col, ty) {
                out.insert(alias.to_ascii_lowercase(), (table, name.clone(), ty));
            }
        }
        if t[end] != Tok::P(',') {
            break;
        }
        start = end + 1;
    }
    out
}

fn tokens(sql: &str) -> Option<Vec<Tok>> {
    let b: Vec<char> = sql.chars().collect();
    let (mut out, mut i, mut depth) = (Vec::new(), 0, 0i32);
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '\'' {
            i += 1;
            while i < b.len() && !(b[i] == '\'' && b.get(i + 1) != Some(&'\'')) {
                i += if b[i] == '\'' { 2 } else { 1 };
            }
            i += 1;
            out.push(Tok::Str);
        } else if c == '"' || c == '`' {
            let start = i + 1;
            i += 1;
            while i < b.len() && b[i] != c {
                i += 1;
            }
            out.push(Tok::Word(b[start..i.min(b.len())].iter().collect()));
            i += 1;
        } else if c.is_alphanumeric() || c == '_' || c == '$' {
            let start = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_' || b[i] == '$') {
                i += 1;
            }
            // A dollar-quoted text holds anything: such a statement is not read here.
            if b[start] == '$' && b.get(start + 1).is_some_and(|c| !c.is_ascii_digit()) {
                return None;
            }
            out.push(Tok::Word(b[start..i].iter().collect()));
        } else if matches!(c, '(' | ')' | ',' | '.' | '*') {
            depth += match c {
                '(' => 1,
                ')' => -1,
                _ => 0,
            };
            if depth < 0 {
                return None;
            }
            out.push(Tok::P(c));
            i += 1;
        } else {
            out.push(Tok::Other);
            i += 1;
        }
    }
    (depth == 0).then_some(out)
}

fn kw(t: Option<&Tok>, k: &str) -> bool {
    matches!(t, Some(Tok::Word(w)) if w.eq_ignore_ascii_case(k))
}

/// The index of the `)` that closes the `(` at `open`.
fn closing(t: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, x) in t.iter().enumerate().skip(open) {
        match x {
            Tok::P('(') => depth += 1,
            Tok::P(')') => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// The indexes of the tokens outside parentheses, in order.
fn top_level(t: &[Tok]) -> Vec<usize> {
    let (mut out, mut depth) = (Vec::new(), 0);
    for (i, x) in t.iter().enumerate() {
        match x {
            Tok::P('(') => depth += 1,
            Tok::P(')') => depth -= 1,
            _ if depth == 0 => out.push(i),
            _ => {}
        }
    }
    out
}

/// Words that end a name where an alias could stand.
const NO_ALIAS: &[&str] = &[
    "WHERE",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "OUTER",
    "CROSS",
    "FULL",
    "ON",
    "USING",
    "NATURAL",
    "INDEXED",
    "NOT",
    "ORDER",
    "GROUP",
    "LIMIT",
    "HAVING",
    "WINDOW",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "OFFSET",
    "FETCH",
    "FOR",
    "RETURNING",
    "LATERAL",
    "TABLESAMPLE",
    "FROM",
    "SELECT",
];

fn alias_at(t: &[Tok], mut i: usize) -> (Option<String>, usize) {
    let as_kw = kw(t.get(i), "AS");
    if as_kw {
        i += 1;
    }
    match t.get(i) {
        Some(Tok::Word(w)) if as_kw || !NO_ALIAS.contains(&w.to_ascii_uppercase().as_str()) => (Some(w.clone()), i + 1),
        _ => (None, i),
    }
}

/// A source of a FROM clause: its name in the statement, its columns (name and side) when
/// they are known, and whether a join can leave its row out.
struct Src {
    name: String,
    cols: Option<Vec<(Option<String>, Option<Side>)>>,
    nullable: bool,
}

impl Src {
    fn column(&self, c: &str) -> Option<Option<Side>> {
        let cols = self.cols.as_ref()?;
        let mut hits = cols.iter().filter(|(n, _)| n.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(c)));
        let (_, side) = hits.next()?;
        Some(if hits.next().is_some() { None } else { self.lift(side) })
    }

    fn lift(&self, side: &Option<Side>) -> Option<Side> {
        side.as_ref().map(|s| Side { nullable: s.nullable || self.nullable, table: s.table.clone() })
    }
}

type TableCols<'a> = &'a dyn Fn(&str) -> Option<(String, Vec<String>)>;
type Ctes = BTreeMap<String, (Vec<Tok>, Option<Vec<String>>)>;

/// Each result column of `positional` with where it comes from (`Side`), when the statement is
/// a SELECT whose FROM clause this reads and it returns `n` columns; `None` otherwise. A column
/// that is not a plain column of one source (an expression, a column of a function) has no side.
/// `table_cols` gives a table's name as the schema writes it and its columns in order.
pub fn join_sides(positional: &str, n: usize, table_cols: TableCols) -> Option<Vec<Option<Side>>> {
    let t = tokens(positional)?;
    let items = select_items(&t, &Ctes::new(), table_cols, 0)?;
    (items.len() == n).then(|| items.into_iter().map(|(_, s)| s).collect())
}

/// Whether a column may be NULL because of a join. `outer` is `has_outer_join` of the
/// statement: without an outer join no column is; when the statement is not read
/// (`sides` is `None`) or the column has no side, every column of it is, as before.
pub fn join_nullable(sides: Option<&[Option<Side>]>, i: usize, origin: Option<&str>, outer: bool) -> bool {
    if !outer {
        return false;
    }
    match sides.and_then(|s| s.get(i)) {
        Some(Some(s)) if s.table.as_deref().zip(origin).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b)) => s.nullable,
        _ => true,
    }
}

fn select_items(t: &[Tok], outer_ctes: &Ctes, table_cols: TableCols, depth: usize) -> Option<Vec<(Option<String>, Option<Side>)>> {
    if depth > 8 {
        return None;
    }
    let mut ctes = outer_ctes.clone();
    let mut i = 0;
    if kw(t.first(), "WITH") {
        i = 1;
        if kw(t.get(i), "RECURSIVE") {
            i += 1;
        }
        loop {
            let Some(Tok::Word(name)) = t.get(i) else { return None };
            i += 1;
            let mut names = None;
            if t.get(i) == Some(&Tok::P('(')) {
                let end = closing(t, i)?;
                names = Some(
                    t[i + 1..end]
                        .iter()
                        .filter_map(|x| match x {
                            Tok::Word(w) => Some(w.clone()),
                            _ => None,
                        })
                        .collect(),
                );
                i = end + 1;
            }
            if !kw(t.get(i), "AS") {
                return None;
            }
            i += 1;
            if kw(t.get(i), "NOT") {
                i += 1;
            }
            if kw(t.get(i), "MATERIALIZED") {
                i += 1;
            }
            if t.get(i) != Some(&Tok::P('(')) {
                return None;
            }
            let end = closing(t, i)?;
            ctes.insert(name.to_ascii_lowercase(), (t[i + 1..end].to_vec(), names));
            i = end + 1;
            if t.get(i) == Some(&Tok::P(',')) {
                i += 1;
            } else {
                break;
            }
        }
    }
    let t = &t[i..];
    if !kw(t.first(), "SELECT") {
        return None;
    }
    let top = top_level(t);
    if top.iter().any(|&k| ["UNION", "INTERSECT", "EXCEPT"].iter().any(|w| kw(t.get(k), w))) {
        return None;
    }
    let mut i = 1;
    if kw(t.get(i), "DISTINCT") {
        i += 1;
        if kw(t.get(i), "ON") && t.get(i + 1) == Some(&Tok::P('(')) {
            i = closing(t, i + 1)? + 1;
        }
    } else if kw(t.get(i), "ALL") {
        i += 1;
    }
    const ENDS: &[&str] = &["WHERE", "GROUP", "HAVING", "ORDER", "LIMIT", "WINDOW", "OFFSET", "FETCH", "FOR", "RETURNING"];
    let ends_at = |from: usize| top.iter().copied().find(|&k| k >= from && ENDS.iter().any(|w| kw(t.get(k), w))).unwrap_or(t.len());
    let from = top.iter().copied().find(|&k| k >= i && kw(t.get(k), "FROM"));
    let list_end = from.unwrap_or_else(|| ends_at(i));
    let srcs = match from {
        Some(f) => from_items(&t[f + 1..ends_at(f + 1)], &ctes, table_cols, depth)?,
        None => Vec::new(),
    };
    let mut out = Vec::new();
    let list = &t[i..list_end];
    let commas: Vec<usize> = top_level(list).into_iter().filter(|&k| list[k] == Tok::P(',')).collect();
    let mut start = 0;
    for end in commas.into_iter().chain([list.len()]) {
        let item = &list[start..end];
        start = end + 1;
        let (expr, alias) = match item {
            [e @ .., a, Tok::Word(w)] if kw(Some(a), "AS") => (e, Some(w.clone())),
            [Tok::Word(_), Tok::Word(w)] | [Tok::Word(_), Tok::P('.'), Tok::Word(_), Tok::Word(w)] if !NO_ALIAS.contains(&w.to_ascii_uppercase().as_str()) => {
                (&item[..item.len() - 1], Some(w.clone()))
            }
            _ => (item, None),
        };
        match expr {
            [Tok::P('*')] => {
                for s in &srcs {
                    out.extend(s.cols.as_ref()?.iter().map(|(n, side)| (n.clone(), s.lift(side))));
                }
            }
            [Tok::Word(q), Tok::P('.'), Tok::P('*')] => {
                let s = srcs.iter().find(|s| s.name.eq_ignore_ascii_case(q))?;
                out.extend(s.cols.as_ref()?.iter().map(|(n, side)| (n.clone(), s.lift(side))));
            }
            [Tok::Word(q), Tok::P('.'), Tok::Word(c)] => {
                let side = srcs.iter().find(|s| s.name.eq_ignore_ascii_case(q)).and_then(|s| s.column(c)).flatten();
                out.push((Some(alias.unwrap_or_else(|| c.clone())), side));
            }
            [Tok::Word(c)] => {
                // A bare name: the one source that has it. Behind `USING` two may, and then the
                // column is nullable when either of them is.
                let found: Vec<Option<Side>> = srcs.iter().filter_map(|s| s.column(c)).collect();
                let side = if srcs.iter().any(|s| s.cols.is_none()) || found.iter().any(|s| s.is_none()) {
                    None
                } else {
                    match found.as_slice() {
                        [one] => one.clone(),
                        [first, ..] => Some(Side {
                            nullable: found.iter().any(|s| s.as_ref().is_some_and(|s| s.nullable)),
                            table: first
                                .as_ref()
                                .and_then(|s| s.table.clone())
                                .filter(|t| found.iter().all(|s| s.as_ref().and_then(|s| s.table.as_ref()) == Some(t))),
                        }),
                        [] => None,
                    }
                };
                out.push((Some(alias.unwrap_or_else(|| c.clone())), side));
            }
            _ => out.push((alias, None)),
        }
    }
    Some(out)
}

#[derive(Clone, Copy, PartialEq)]
enum JoinKind {
    Inner,
    Left,
    Right,
    Full,
}

/// The sources of a FROM clause, each marked when a join can leave its row out.
fn from_items(t: &[Tok], ctes: &Ctes, table_cols: TableCols, depth: usize) -> Option<Vec<Src>> {
    let mut srcs: Vec<Src> = Vec::new();
    let (mut i, mut kind) = (0, JoinKind::Inner);
    loop {
        let (mut group, next) = source(t, i, ctes, table_cols, depth)?;
        match kind {
            JoinKind::Inner => {}
            JoinKind::Left => group.iter_mut().for_each(|s| s.nullable = true),
            JoinKind::Right => srcs.iter_mut().for_each(|s| s.nullable = true),
            JoinKind::Full => {
                srcs.iter_mut().for_each(|s| s.nullable = true);
                group.iter_mut().for_each(|s| s.nullable = true);
            }
        }
        srcs.extend(group);
        // Past `ON ...`, `USING (...)` and anything else to the next join.
        let mut k = next;
        let mut depth_here = 0;
        let found = loop {
            match t.get(k) {
                None => break None,
                Some(Tok::P('(')) => depth_here += 1,
                Some(Tok::P(')')) => depth_here -= 1,
                Some(Tok::P(',')) if depth_here == 0 => break Some((JoinKind::Inner, k + 1)),
                Some(Tok::Word(w)) if depth_here == 0 => {
                    let w = w.to_ascii_uppercase();
                    let function = t.get(k + 1) == Some(&Tok::P('('));
                    if matches!(w.as_str(), "NATURAL" | "LEFT" | "RIGHT" | "FULL" | "INNER" | "CROSS" | "JOIN") && !function {
                        let mut j = k;
                        let mut kind = JoinKind::Inner;
                        while let Some(Tok::Word(x)) = t.get(j) {
                            match x.to_ascii_uppercase().as_str() {
                                "NATURAL" | "INNER" | "CROSS" | "OUTER" => {}
                                "LEFT" => kind = JoinKind::Left,
                                "RIGHT" => kind = JoinKind::Right,
                                "FULL" => kind = JoinKind::Full,
                                "JOIN" => break,
                                _ => return None,
                            }
                            j += 1;
                        }
                        if !kw(t.get(j), "JOIN") {
                            return None;
                        }
                        break Some((kind, j + 1));
                    }
                }
                _ => {}
            }
            k += 1;
        };
        match found {
            Some((next_kind, at)) => {
                kind = next_kind;
                i = at;
            }
            None => return Some(srcs),
        }
    }
}

/// One source at `i`: a table, a name from `WITH`, a subquery, a function, or a join in
/// parentheses (which gives several). Returns them and where the tokens after them start.
fn source(t: &[Tok], mut i: usize, ctes: &Ctes, table_cols: TableCols, depth: usize) -> Option<(Vec<Src>, usize)> {
    while kw(t.get(i), "LATERAL") || kw(t.get(i), "ONLY") {
        i += 1;
    }
    match t.get(i)? {
        Tok::P('(') => {
            let end = closing(t, i)?;
            let inner = &t[i + 1..end];
            if kw(inner.first(), "SELECT") || kw(inner.first(), "WITH") || kw(inner.first(), "VALUES") {
                let cols = select_items(inner, ctes, table_cols, depth + 1);
                let (alias, mut next) = alias_at(t, end + 1);
                let cols = if t.get(next) == Some(&Tok::P('(')) {
                    let close = closing(t, next)?;
                    let names: Vec<String> = t[next + 1..close]
                        .iter()
                        .filter_map(|x| match x {
                            Tok::Word(w) => Some(w.clone()),
                            _ => None,
                        })
                        .collect();
                    next = close + 1;
                    renamed(cols, &names)
                } else {
                    cols
                };
                Some((vec![Src { name: alias.unwrap_or_default(), cols, nullable: false }], next))
            } else {
                let group = from_items(inner, ctes, table_cols, depth + 1)?;
                Some((group, end + 1))
            }
        }
        Tok::Word(first) => {
            let mut name = first.clone();
            let mut j = i + 1;
            while t.get(j) == Some(&Tok::P('.')) {
                let Some(Tok::Word(w)) = t.get(j + 1) else { return None };
                name = w.clone();
                j += 2;
            }
            if t.get(j) == Some(&Tok::P('(')) {
                // A function that gives rows (`json_each(...)`, `generate_series(...)`).
                let close = closing(t, j)?;
                let (alias, next) = alias_at(t, close + 1);
                return Some((vec![Src { name: alias.unwrap_or(name), cols: None, nullable: false }], next));
            }
            let cols = match ctes.get(&name.to_ascii_lowercase()) {
                Some((body, names)) => {
                    let cols = select_items(body, ctes, table_cols, depth + 1);
                    match names {
                        Some(names) => renamed(cols, names),
                        None => cols,
                    }
                }
                None => table_cols(&name)
                    .map(|(table, cols)| cols.into_iter().map(|c| (Some(c), Some(Side { nullable: false, table: Some(table.clone()) }))).collect()),
            };
            let (alias, next) = alias_at(t, j);
            Some((vec![Src { name: alias.unwrap_or(name), cols, nullable: false }], next))
        }
        _ => None,
    }
}

/// A subquery's or `WITH` name's columns under the names a column list gives them.
fn renamed(cols: Option<Vec<(Option<String>, Option<Side>)>>, names: &[String]) -> Option<Vec<(Option<String>, Option<Side>)>> {
    let cols = cols?;
    (cols.len() == names.len()).then(|| cols.into_iter().zip(names).map(|((_, s), n)| (Some(n.clone()), s)).collect())
}

/// Per-script cache of clean SQLite L1 descriptions and seed ids stored in
/// `<app.root>/.kumi/sql-cache.json`. Only error-free scripts and seeds are cached, keyed by
/// `(schema_hash, script_sql_hash)` so edits to `body.rs`, `view.html`, or `[input]` rules reuse
/// SQLite's prepare + EXPLAIN + seed results without re-opening in-memory databases.
mod cache {
    use crate::spec::{App, Col, Returns, Spec, Ty, Watch, WatchKey};
    use kumi_rt::checksum::{Sha256, sha256};
    use kumi_rt::json;
    use kumi_rt::sha;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    /// Raised when what a description says changes for the same schema and SQL (v2: the
    /// side of an outer join, the key of a `WITHOUT ROWID` table), so a kept one is not used again.
    const VERSION: &str = "v2";

    pub(super) struct CachedQuery {
        pub positional: String,
        pub order: Vec<String>,
        pub cols: Vec<Col>,
        pub reads: BTreeSet<String>,
        pub writes: BTreeSet<String>,
    }

    pub(super) struct CachedSpec {
        pub live: bool,
        pub watch: Vec<Watch>,
        pub queries: Vec<CachedQuery>,
    }

    pub(super) struct SqlCache {
        pub schema_hash: String,
        pub inv_hash: String,
        pub inv_ok: bool,
        pub seed_hash: String,
        pub seed_ids: Option<Vec<i64>>,
        pub specs: BTreeMap<String, CachedSpec>,
    }

    fn path_of(app: &App) -> Option<PathBuf> {
        if app.root.as_os_str().is_empty() || !app.root.is_dir() {
            return None;
        }
        Some(app.root.join(".kumi").join("sql-cache.json"))
    }

    fn feed_str(h: &mut Sha256, s: &str) {
        h.update(&(s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    }

    pub(super) fn schema_hash(schema: &str) -> String {
        sha::hex(&sha256(schema.as_bytes()))
    }

    pub(super) fn seed_hash(app: &App) -> String {
        let mut h = Sha256::default();
        if let Some(f) = &app.seed_file {
            feed_str(&mut h, f);
        }
        if let Some(s) = &app.seed {
            h.update(&[1]);
            feed_str(&mut h, s);
        }
        sha::hex(&h.finish())
    }

    pub(super) fn invariants_hash(app: &App) -> String {
        let mut h = Sha256::default();
        for inv in &app.invariants {
            feed_str(&mut h, &inv.name);
            feed_str(&mut h, &inv.sql);
            h.update(&inv.is.to_le_bytes());
        }
        sha::hex(&h.finish())
    }

    pub(super) fn spec_hash(s: &Spec) -> String {
        let mut h = Sha256::default();
        // File names identify diagnostics only. A clean description can be
        // shared by any script with the same SQL contract. Kind matters for
        // the page write check, including changes to an existing script.
        h.update(&[s.kind as u8, s.live as u8]);
        for t in &s.reads {
            feed_str(&mut h, t);
        }
        h.update(&[0xff]);
        for t in &s.writes {
            feed_str(&mut h, t);
        }
        h.update(&[0xfe]);
        for w in &s.watch {
            feed_str(&mut h, &w.table);
            match &w.key {
                None => h.update(&[0]),
                Some((col, WatchKey::ActorId)) => {
                    h.update(&[1]);
                    feed_str(&mut h, col);
                }
                Some((col, WatchKey::ActorSub)) => {
                    h.update(&[3]);
                    feed_str(&mut h, col);
                }
                Some((col, WatchKey::Input(f))) => {
                    h.update(&[2]);
                    feed_str(&mut h, col);
                    feed_str(&mut h, f);
                }
            }
        }
        h.update(&[0xfd]);
        for inv in &s.invariants {
            feed_str(&mut h, &inv.name);
            feed_str(&mut h, &inv.sql);
            h.update(&inv.is.to_le_bytes());
        }
        h.update(&[0xfc]);
        for ex in &s.examples {
            feed_str(&mut h, &ex.name);
            for (sql, _) in &ex.db {
                h.update(&[1]);
                feed_str(&mut h, sql);
            }
            for (sql, _) in &ex.db_rows {
                h.update(&[2]);
                feed_str(&mut h, sql);
            }
        }
        h.update(&[0xfb]);
        for q in &s.queries {
            feed_str(&mut h, &q.name);
            feed_str(&mut h, &q.sql);
            h.update(&[q.allow_scan as u8, q.custom_plan as u8]);
            for (a, ty, opt) in &q.args {
                feed_str(&mut h, a);
                feed_str(&mut h, ty.name());
                h.update(&[*opt as u8]);
            }
            h.update(&[0xfa]);
            for l in &q.lists {
                feed_str(&mut h, l);
            }
            h.update(&[0xf9]);
            match q.returns {
                Returns::One => h.update(&[1]),
                Returns::OneOpt => h.update(&[2]),
                Returns::Many => h.update(&[3]),
                Returns::Exec => h.update(&[4]),
                Returns::Id => h.update(&[5]),
                Returns::Scalar(ty, opt) => {
                    h.update(&[6, opt as u8]);
                    feed_str(&mut h, ty.name());
                }
            }
            for (k, (ty, opt)) in &q.cols_override {
                feed_str(&mut h, k);
                feed_str(&mut h, ty.name());
                h.update(&[*opt as u8]);
            }
        }
        sha::hex(&h.finish())
    }

    fn ty_from_str(s: &str) -> Option<Ty> {
        match s {
            "int" => Some(Ty::Int),
            "float" => Some(Ty::Float),
            "text" => Some(Ty::Text),
            "bool" => Some(Ty::Bool),
            "date" => Some(Ty::Date),
            "datetime" => Some(Ty::DateTime),
            "uuid" => Some(Ty::Uuid),
            "json" => Some(Ty::Json),
            _ => None,
        }
    }

    /// Zero-DOM streaming reader for `.kumi/sql-cache.json` (avoids allocating a full `Json` AST
    /// for 200+ KB caches on 300-script apps).
    struct Reader<'a> {
        b: &'a [u8],
        i: usize,
    }

    impl<'a> Reader<'a> {
        fn new(s: &'a str) -> Self {
            Self { b: s.as_bytes(), i: 0 }
        }
        #[inline]
        fn ws(&mut self) {
            while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
                self.i += 1;
            }
        }
        #[inline]
        fn peek(&mut self) -> Option<u8> {
            self.ws();
            self.b.get(self.i).copied()
        }
        #[inline]
        fn eat(&mut self, c: u8) -> Option<()> {
            self.ws();
            if self.b.get(self.i) == Some(&c) {
                self.i += 1;
                Some(())
            } else {
                None
            }
        }
        fn str_raw(&mut self) -> Option<String> {
            self.eat(b'"')?;
            let start = self.i;
            while self.i < self.b.len() {
                let c = self.b[self.i];
                if c == b'"' {
                    let s = std::str::from_utf8(&self.b[start..self.i]).ok()?.to_string();
                    self.i += 1;
                    return Some(s);
                }
                if c == b'\\' {
                    break;
                }
                self.i += 1;
            }
            let mut out = std::str::from_utf8(&self.b[start..self.i]).ok()?.to_string();
            while self.i < self.b.len() {
                let c = self.b[self.i];
                if c == b'"' {
                    self.i += 1;
                    return Some(out);
                }
                if c == b'\\' {
                    self.i += 1;
                    let esc = *self.b.get(self.i)?;
                    self.i += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
                            let code = u32::from_str_radix(hex, 16).ok()?;
                            self.i += 4;
                            if (0xD800..=0xDBFF).contains(&code) && self.b.get(self.i..self.i + 2) == Some(b"\\u") {
                                self.i += 2;
                                let lo = u32::from_str_radix(std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?, 16).ok()?;
                                self.i += 4;
                                let cp = 0x10000 + ((code - 0xD800) << 10) + (lo.checked_sub(0xDC00)?);
                                out.push(char::from_u32(cp)?);
                            } else {
                                out.push(char::from_u32(code)?);
                            }
                        }
                        _ => return None,
                    }
                } else {
                    let s0 = self.i;
                    while self.i < self.b.len() && !matches!(self.b[self.i], b'"' | b'\\') {
                        self.i += 1;
                    }
                    out.push_str(std::str::from_utf8(&self.b[s0..self.i]).ok()?);
                }
            }
            None
        }
        fn bool_val(&mut self) -> Option<bool> {
            self.ws();
            if self.b[self.i..].starts_with(b"true") {
                self.i += 4;
                Some(true)
            } else if self.b[self.i..].starts_with(b"false") {
                self.i += 5;
                Some(false)
            } else {
                None
            }
        }
        fn int_val(&mut self) -> Option<i64> {
            self.ws();
            let start = self.i;
            if self.b.get(self.i) == Some(&b'-') {
                self.i += 1;
            }
            while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                self.i += 1;
            }
            std::str::from_utf8(&self.b[start..self.i]).ok()?.parse().ok()
        }
        fn str_vec(&mut self) -> Option<Vec<String>> {
            self.eat(b'[')?;
            let mut v = Vec::new();
            if self.peek() == Some(b']') {
                self.i += 1;
                return Some(v);
            }
            loop {
                v.push(self.str_raw()?);
                match self.peek()? {
                    b',' => self.i += 1,
                    b']' => {
                        self.i += 1;
                        return Some(v);
                    }
                    _ => return None,
                }
            }
        }
        fn str_set(&mut self) -> Option<BTreeSet<String>> {
            self.eat(b'[')?;
            let mut s = BTreeSet::new();
            if self.peek() == Some(b']') {
                self.i += 1;
                return Some(s);
            }
            loop {
                s.insert(self.str_raw()?);
                match self.peek()? {
                    b',' => self.i += 1,
                    b']' => {
                        self.i += 1;
                        return Some(s);
                    }
                    _ => return None,
                }
            }
        }
        fn int_vec(&mut self) -> Option<Vec<i64>> {
            self.eat(b'[')?;
            let mut v = Vec::new();
            if self.peek() == Some(b']') {
                self.i += 1;
                return Some(v);
            }
            loop {
                v.push(self.int_val()?);
                match self.peek()? {
                    b',' => self.i += 1,
                    b']' => {
                        self.i += 1;
                        return Some(v);
                    }
                    _ => return None,
                }
            }
        }
        fn skip_val(&mut self) -> Option<()> {
            match self.peek()? {
                b'"' => {
                    let _ = self.str_raw()?;
                }
                b'{' => {
                    self.i += 1;
                    if self.peek() == Some(b'}') {
                        self.i += 1;
                        return Some(());
                    }
                    loop {
                        let _ = self.str_raw()?;
                        self.eat(b':')?;
                        self.skip_val()?;
                        match self.peek()? {
                            b',' => self.i += 1,
                            b'}' => {
                                self.i += 1;
                                break;
                            }
                            _ => return None,
                        }
                    }
                }
                b'[' => {
                    self.i += 1;
                    if self.peek() == Some(b']') {
                        self.i += 1;
                        return Some(());
                    }
                    loop {
                        self.skip_val()?;
                        match self.peek()? {
                            b',' => self.i += 1,
                            b']' => {
                                self.i += 1;
                                break;
                            }
                            _ => return None,
                        }
                    }
                }
                b't' => {
                    if !self.b[self.i..].starts_with(b"true") {
                        return None;
                    }
                    self.i += 4;
                }
                b'f' => {
                    if !self.b[self.i..].starts_with(b"false") {
                        return None;
                    }
                    self.i += 5;
                }
                b'n' => {
                    if !self.b[self.i..].starts_with(b"null") {
                        return None;
                    }
                    self.i += 4;
                }
                b'-' | b'0'..=b'9' => {
                    while self.i < self.b.len() && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                        self.i += 1;
                    }
                }
                _ => return None,
            }
            Some(())
        }
        fn parse_watch(&mut self) -> Option<Watch> {
            self.eat(b'{')?;
            let mut table = None;
            let mut key = None;
            if self.peek() != Some(b'}') {
                loop {
                    let k = self.str_raw()?;
                    self.eat(b':')?;
                    match k.as_str() {
                        "t" => table = Some(self.str_raw()?),
                        "k" => {
                            if self.peek() == Some(b'n') {
                                self.skip_val()?;
                            } else {
                                self.eat(b'{')?;
                                let mut col = None;
                                let mut kind = None;
                                if self.peek() != Some(b'}') {
                                    loop {
                                        let kk = self.str_raw()?;
                                        self.eat(b':')?;
                                        match kk.as_str() {
                                            "c" => col = Some(self.str_raw()?),
                                            "a" => match self.peek()? {
                                                b't' | b'f' => {
                                                    if self.bool_val()? {
                                                        kind = Some(WatchKey::ActorId);
                                                    }
                                                }
                                                b'"' => {
                                                    if self.str_raw()? == "sub" {
                                                        kind = Some(WatchKey::ActorSub);
                                                    }
                                                }
                                                _ => return None,
                                            },
                                            "i" => kind = Some(WatchKey::Input(self.str_raw()?)),
                                            _ => self.skip_val()?,
                                        }
                                        match self.peek()? {
                                            b',' => self.i += 1,
                                            b'}' => {
                                                self.i += 1;
                                                break;
                                            }
                                            _ => return None,
                                        }
                                    }
                                } else {
                                    self.i += 1;
                                }
                                key = Some((col?, kind?));
                            }
                        }
                        _ => self.skip_val()?,
                    }
                    match self.peek()? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
            } else {
                self.i += 1;
            }
            Some(Watch { table: table?, key })
        }
        fn parse_col(&mut self) -> Option<Col> {
            self.eat(b'{')?;
            let mut name = None;
            let mut ty = None;
            let mut nullable = false;
            if self.peek() != Some(b'}') {
                loop {
                    let k = self.str_raw()?;
                    self.eat(b':')?;
                    match k.as_str() {
                        "n" => name = Some(self.str_raw()?),
                        "t" => ty = ty_from_str(&self.str_raw()?),
                        "u" => nullable = self.bool_val()?,
                        _ => self.skip_val()?,
                    }
                    match self.peek()? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
            } else {
                self.i += 1;
            }
            Some(Col { name: name?, ty: ty?, nullable })
        }
        fn parse_query(&mut self) -> Option<CachedQuery> {
            self.eat(b'{')?;
            let mut positional = None;
            let mut order = None;
            let mut reads = None;
            let mut writes = None;
            let mut cols = None;
            if self.peek() != Some(b'}') {
                loop {
                    let k = self.str_raw()?;
                    self.eat(b':')?;
                    match k.as_str() {
                        "p" => positional = Some(self.str_raw()?),
                        "o" => order = Some(self.str_vec()?),
                        "r" => reads = Some(self.str_set()?),
                        "w" => writes = Some(self.str_set()?),
                        "c" => {
                            self.eat(b'[')?;
                            let mut cs = Vec::new();
                            if self.peek() != Some(b']') {
                                loop {
                                    cs.push(self.parse_col()?);
                                    match self.peek()? {
                                        b',' => self.i += 1,
                                        b']' => {
                                            self.i += 1;
                                            break;
                                        }
                                        _ => return None,
                                    }
                                }
                            } else {
                                self.i += 1;
                            }
                            cols = Some(cs);
                        }
                        _ => self.skip_val()?,
                    }
                    match self.peek()? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
            } else {
                self.i += 1;
            }
            Some(CachedQuery { positional: positional?, order: order?, cols: cols?, reads: reads?, writes: writes? })
        }
        fn parse_spec(&mut self) -> Option<CachedSpec> {
            self.eat(b'{')?;
            let mut live = false;
            let mut watch = Vec::new();
            let mut queries = Vec::new();
            let (mut saw_w, mut saw_q) = (false, false);
            if self.peek() != Some(b'}') {
                loop {
                    let k = self.str_raw()?;
                    self.eat(b':')?;
                    match k.as_str() {
                        "live" => live = self.bool_val()?,
                        "watch" => {
                            saw_w = true;
                            self.eat(b'[')?;
                            if self.peek() != Some(b']') {
                                loop {
                                    watch.push(self.parse_watch()?);
                                    match self.peek()? {
                                        b',' => self.i += 1,
                                        b']' => {
                                            self.i += 1;
                                            break;
                                        }
                                        _ => return None,
                                    }
                                }
                            } else {
                                self.i += 1;
                            }
                        }
                        "q" => {
                            saw_q = true;
                            self.eat(b'[')?;
                            if self.peek() != Some(b']') {
                                loop {
                                    queries.push(self.parse_query()?);
                                    match self.peek()? {
                                        b',' => self.i += 1,
                                        b']' => {
                                            self.i += 1;
                                            break;
                                        }
                                        _ => return None,
                                    }
                                }
                            } else {
                                self.i += 1;
                            }
                        }
                        _ => self.skip_val()?,
                    }
                    match self.peek()? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
            } else {
                self.i += 1;
            }
            (saw_w && saw_q).then_some(CachedSpec { live, watch, queries })
        }
    }

    pub(super) fn load(app: &App, want_schema: &str, want_inv: &str, want_seed: &str) -> SqlCache {
        let empty = || SqlCache {
            schema_hash: want_schema.to_string(),
            inv_hash: want_inv.to_string(),
            inv_ok: false,
            seed_hash: want_seed.to_string(),
            seed_ids: None,
            specs: BTreeMap::new(),
        };
        let Some(path) = path_of(app) else { return empty() };
        let Ok(text) = std::fs::read_to_string(&path) else { return empty() };
        let mut r = Reader::new(&text);
        let parsed = (|| -> Option<SqlCache> {
            r.eat(b'{')?;
            let mut version_ok = false;
            let mut schema_ok = false;
            let mut inv_match = false;
            let mut inv_ok_raw = false;
            let mut seed_match = false;
            let mut seed_ids_raw = None;
            let mut specs = BTreeMap::new();
            if r.peek() != Some(b'}') {
                loop {
                    let k = r.str_raw()?;
                    r.eat(b':')?;
                    match k.as_str() {
                        "v" => version_ok = r.str_raw()? == VERSION,
                        "s" => {
                            schema_ok = r.str_raw()? == want_schema;
                            if !version_ok || !schema_ok {
                                return None;
                            }
                        }
                        "i" => inv_match = r.str_raw()? == want_inv,
                        "io" => inv_ok_raw = r.bool_val()?,
                        "sh" => seed_match = r.str_raw()? == want_seed,
                        "si" => seed_ids_raw = Some(r.int_vec()?),
                        "e" => {
                            r.eat(b'{')?;
                            if r.peek() != Some(b'}') {
                                loop {
                                    let sk = r.str_raw()?;
                                    r.eat(b':')?;
                                    let cs = r.parse_spec()?;
                                    specs.insert(sk, cs);
                                    match r.peek()? {
                                        b',' => r.i += 1,
                                        b'}' => {
                                            r.i += 1;
                                            break;
                                        }
                                        _ => return None,
                                    }
                                }
                            } else {
                                r.i += 1;
                            }
                        }
                        _ => r.skip_val()?,
                    }
                    match r.peek()? {
                        b',' => r.i += 1,
                        b'}' => {
                            r.i += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
            }
            if !version_ok || !schema_ok {
                return None;
            }
            Some(SqlCache {
                schema_hash: want_schema.to_string(),
                inv_hash: want_inv.to_string(),
                inv_ok: inv_match && inv_ok_raw,
                seed_hash: want_seed.to_string(),
                seed_ids: if seed_match { seed_ids_raw } else { None },
                specs,
            })
        })();
        parsed.unwrap_or_else(empty)
    }

    pub(super) fn from_spec(s: &Spec) -> CachedSpec {
        CachedSpec {
            live: s.live,
            watch: s.watch.clone(),
            queries: s
                .queries
                .iter()
                .map(|q| CachedQuery {
                    positional: q.positional.clone(),
                    order: q.order.clone(),
                    cols: q.cols.clone(),
                    reads: q.reads.clone(),
                    writes: q.writes.clone(),
                })
                .collect(),
        }
    }

    pub(super) fn apply(s: &mut Spec, cs: &CachedSpec) -> bool {
        if s.queries.len() != cs.queries.len() {
            return false;
        }
        s.live = cs.live;
        s.watch = cs.watch.clone();
        for (q, cq) in s.queries.iter_mut().zip(&cs.queries) {
            q.positional = cq.positional.clone();
            q.order = cq.order.clone();
            q.cols = cq.cols.clone();
            q.reads = cq.reads.clone();
            q.writes = cq.writes.clone();
        }
        true
    }

    pub(super) fn save(app: &App, cache: &SqlCache) {
        let Some(path) = path_of(app) else { return };
        if let Some(dir) = path.parent()
            && std::fs::create_dir_all(dir).is_err()
        {
            return;
        }
        let mut out = String::with_capacity(cache.specs.len() * 256 + 160);
        out.push_str("{\"v\":");
        json::str_into(&mut out, VERSION);
        out.push_str(",\"s\":");
        json::str_into(&mut out, &cache.schema_hash);
        out.push_str(",\"i\":");
        json::str_into(&mut out, &cache.inv_hash);
        out.push_str(",\"io\":");
        out.push_str(if cache.inv_ok { "true" } else { "false" });
        if let Some(ids) = &cache.seed_ids {
            out.push_str(",\"sh\":");
            json::str_into(&mut out, &cache.seed_hash);
            out.push_str(",\"si\":");
            json::ints_into(&mut out, ids);
        }
        out.push_str(",\"e\":{");
        for (si, (k, cs)) in cache.specs.iter().enumerate() {
            if si > 0 {
                out.push(',');
            }
            json::str_into(&mut out, k);
            out.push_str(":{\"live\":");
            out.push_str(if cs.live { "true" } else { "false" });
            out.push_str(",\"watch\":[");
            for (wi, w) in cs.watch.iter().enumerate() {
                if wi > 0 {
                    out.push(',');
                }
                out.push_str("{\"t\":");
                json::str_into(&mut out, &w.table);
                if let Some((col, kind)) = &w.key {
                    out.push_str(",\"k\":{\"c\":");
                    json::str_into(&mut out, col);
                    match kind {
                        WatchKey::ActorId => out.push_str(",\"a\":true"),
                        WatchKey::ActorSub => out.push_str(",\"a\":\"sub\""),
                        WatchKey::Input(f) => {
                            out.push_str(",\"i\":");
                            json::str_into(&mut out, f);
                        }
                    }
                    out.push('}');
                }
                out.push('}');
            }
            out.push_str("],\"q\":[");
            for (qi, q) in cs.queries.iter().enumerate() {
                if qi > 0 {
                    out.push(',');
                }
                out.push_str("{\"p\":");
                json::str_into(&mut out, &q.positional);
                out.push_str(",\"o\":");
                json::strs_into(&mut out, &q.order);
                out.push_str(",\"r\":[");
                for (ri, r) in q.reads.iter().enumerate() {
                    if ri > 0 {
                        out.push(',');
                    }
                    json::str_into(&mut out, r);
                }
                out.push_str("],\"w\":[");
                for (wi, w) in q.writes.iter().enumerate() {
                    if wi > 0 {
                        out.push(',');
                    }
                    json::str_into(&mut out, w);
                }
                out.push_str("],\"c\":[");
                for (ci, c) in q.cols.iter().enumerate() {
                    if ci > 0 {
                        out.push(',');
                    }
                    out.push_str("{\"n\":");
                    json::str_into(&mut out, &c.name);
                    out.push_str(",\"t\":");
                    json::str_into(&mut out, c.ty.name());
                    out.push_str(",\"u\":");
                    out.push_str(if c.nullable { "true" } else { "false" });
                    out.push('}');
                }
                out.push_str("]}");
            }
            out.push_str("]}");
        }
        out.push_str("}}");
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, out).is_ok() && std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// Run L1 over the app. Fills in the described parts of every query, and the ids the seed
/// file gives. Scripts of the shards in `skip` are left alone: those shards have errors
/// already, and the other shards are checked without waiting for them.
pub fn check(app: &mut App, skip: &BTreeSet<String>, d: &mut Diags) {
    check_database(app, skip, d);
    // Compare after description, including results restored from either SQL cache.
    for s in &app.specs {
        if skip.contains(&s.id) || skip.contains(&s.shard) || !s.queries.iter().any(|q| q.row_type.is_some()) {
            continue;
        }
        let mut rows = BTreeMap::<String, &Query>::new();
        for q in &s.queries {
            let name = q.rust_row();
            if q.row_type.is_some()
                && (!(name.ends_with("Row")
                    && name.starts_with(|c: char| c.is_ascii_uppercase())
                    && name.chars().all(|c| c.is_ascii_alphanumeric())
                    && name.len() <= 64)
                    || !matches!(q.returns, Returns::Many | Returns::One | Returns::OneOpt))
            {
                d.fix(
                    "E103",
                    &s.file,
                    format!("{}: invalid row_type `{name}`", q.diag_ctx()),
                    "use a capitalized name ending in Row, such as NamedRow, on a one, one? or many query",
                );
            }
            if q.cols.is_empty() {
                continue;
            }
            if let Some(first) = rows.insert(name.clone(), q)
                && first.cols != q.cols
            {
                d.fix(
                    "E103",
                    &s.file,
                    format!("{} and {} disagree on the columns of row_type `{name}`", first.diag_ctx(), q.diag_ctx()),
                    "select the same column names, order, types and nullability, or use different row_type names",
                );
            }
        }
    }
}

fn check_database(app: &mut App, skip: &BTreeSet<String>, d: &mut Diags) {
    if app.database == crate::spec::Database::Postgres {
        return crate::pg::check(app, skip, d);
    }
    let sh = cache::schema_hash(&app.schema);
    let ih = cache::invariants_hash(app);
    let seed_h = cache::seed_hash(app);
    let mut cached = cache::load(app, &sh, &ih, &seed_h);
    let mut missed = Vec::new();
    for s in &mut app.specs {
        if skip.contains(&s.id) || skip.contains(&s.shard) {
            continue;
        }
        let kh = cache::spec_hash(s);
        if let Some(cs) = cached.specs.get(&kh)
            && cache::apply(s, cs)
        {
            continue;
        }
        missed.push((s, kh));
    }
    let mut dirty = false;
    if !cached.inv_ok || !missed.is_empty() {
        let desc = match Describer::new(&app.schema) {
            Ok(x) => x,
            Err(e) => {
                d.err("E108", "schema.sql", format!("does not load: {e}"));
                return;
            }
        };
        if !cached.inv_ok {
            let before = d.list.len();
            for inv in &app.invariants {
                if let Err(e) = desc.check_select(&inv.sql) {
                    d.err("E110", "kumi.toml", format!("invariant `{}`: {e}", inv.name));
                }
            }
            if d.list.len() == before {
                cached.inv_ok = true;
                dirty = true;
            }
        }
        // A small set of repeated queries is cheaper to prepare once than to
        // load the schema on every core. The first worker reuses the connection
        // that checked the invariants. Merge independent chunks in script order.
        let threads = crate::driver::available_cpus().min(6);
        let parallel = threads > 1 && missed.len() >= 32 && missed.iter().map(|(_, k)| k).collect::<BTreeSet<_>>().len() >= 32;
        let check_chunk = |desc: &Describer, chunk: &mut [(&mut Spec, String)]| {
            let mut found = Diags::default();
            let mut clean = BTreeMap::new();
            for (s, key) in chunk {
                if let Some(cs) = clean.get(key)
                    && cache::apply(s, cs)
                {
                    continue;
                }
                let before = found.list.len();
                desc.check_spec(s, &mut found);
                if found.list.len() == before {
                    clean.insert(std::mem::take(key), cache::from_spec(s));
                }
            }
            (found, clean)
        };
        let mut merge = |(found, clean): (Diags, BTreeMap<String, cache::CachedSpec>)| {
            d.list.extend(found.list);
            dirty |= !clean.is_empty();
            cached.specs.extend(clean);
        };
        if parallel {
            let chunk_size = missed.len().div_ceil(threads);
            let schema = &app.schema;
            std::thread::scope(|scope| {
                let mut chunks = missed.chunks_mut(chunk_size);
                let first = chunks.next().unwrap();
                let handles: Vec<_> = chunks.map(|chunk| scope.spawn(move || Describer::new(schema).map(|local| check_chunk(&local, chunk)))).collect();
                merge(check_chunk(&desc, first));
                for handle in handles {
                    match handle.join().unwrap() {
                        Ok(results) => merge(results),
                        Err(e) => {
                            let mut found = Diags::default();
                            found.err("E108", "schema.sql", format!("does not load: {e}"));
                            merge((found, BTreeMap::new()));
                        }
                    }
                }
            });
        } else {
            merge(check_chunk(&desc, &mut missed));
        }
    }
    if let Some(ids) = &cached.seed_ids {
        app.seed_ids = ids.clone();
    } else {
        let before = d.list.len();
        crate::seed::check(app, d);
        if d.list.len() == before {
            cached.seed_ids = Some(app.seed_ids.clone());
            dirty = true;
        }
    }
    if dirty {
        cache::save(app, &cached);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plan of `sql` as SQLite runs it with `arg` bound: the details of EXPLAIN QUERY PLAN.
    fn plan_with(conn: &Connection, sql: &str, arg: &str) -> String {
        let mut st = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = st.query_map([arg], |r| r.get::<_, String>(3)).unwrap();
        rows.map(|r| r.unwrap()).collect::<Vec<_>>().join("; ")
    }

    #[test]
    fn a_scan_is_judged_on_the_plan_the_server_runs() {
        let schema = "CREATE TABLE notes (id INTEGER PRIMARY KEY, title TEXT NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_title ON notes (title);\n";
        let sql = "SELECT body FROM notes WHERE title GLOB ?1";
        // Left to itself, SQLite plans this statement again once a value is bound and then
        // walks the index for a pattern with a fixed start: the plan depends on the argument.
        let plain = Connection::open_in_memory().unwrap();
        plain.execute_batch(schema).unwrap();
        assert!(plan_with(&plain, sql, "Re:*").starts_with("SEARCH notes USING INDEX notes_title"), "{}", plan_with(&plain, sql, "Re:*"));
        // The checker and the server both hold the plan to what it is before any value is
        // bound, so the checker's "this reads every row" is about the plan that runs.
        let checker = Describer::new(schema).unwrap();
        let server = kumi_rt::sqlite::Sqlite::memory();
        server.c.execute_batch(schema).unwrap();
        for arg in ["Re:*", "*", ""] {
            assert_eq!(plan_with(&checker.conn, sql, arg), "SCAN notes", "checker, {arg:?}");
            assert_eq!(plan_with(&server.c, sql, arg), "SCAN notes", "server, {arg:?}");
        }
        // A query by key is a search under the setting too.
        let by_title = "SELECT body FROM notes WHERE title = ?1";
        assert_eq!(plan_with(&checker.conn, by_title, "x"), plan_with(&server.c, by_title, "x"));
        assert!(plan_with(&server.c, by_title, "x").starts_with("SEARCH notes USING INDEX notes_title"));
    }
    #[test]
    fn postgres_null_tests_cast_only_parameter_tokens() {
        let sql = "SELECT $$?1 IS NULL$$, ':x IS NULL', :x /* gap */ IS NULL, :x IS NOT NULL, :x::text IS NULL, label = :x";
        let (got, order, _) = rewrite(sql, true, &|_| None, &|_| Some("text"));
        assert_eq!(got, "SELECT $$?1 IS NULL$$, ':x IS NULL', ?1::text IS NULL, ?1::text IS NOT NULL, ?1::text IS NULL, label = ?1");
        assert_eq!(order, ["x"]);
    }

    #[test]
    fn rewrites_named_parameters() {
        let (sql, order) = rewrite_named("SELECT ':x', a::int FROM t -- :c\n WHERE a = :id AND b = :name OR c = :id", false);
        assert_eq!(sql, "SELECT ':x', a::int FROM t WHERE a = ?1 AND b = ?2 OR c = ?1");
        assert_eq!(order, vec!["id", "name"]);
    }

    #[test]
    fn what_a_statement_quotes_is_copied_byte_for_byte() {
        for pg in [false, true] {
            let same = |sql: &str| assert_eq!(rewrite_named(sql, pg).0, sql, "postgres: {pg}");
            // Two spaces, a tab and a line break inside a string are the author's.
            same("SELECT replace(name, '  ', ' ') FROM t WHERE status = 'in  progress'");
            same("SELECT 'a\tb', 'line one\nline two', 'it''s  :x' FROM t");
            same("SELECT \"odd  name\", \"a\"\"  b\" FROM t");
            // Around them, white space collapses and comments go.
            assert_eq!(rewrite_named("SELECT  'a  b' ,\n\t x  FROM   t", pg).0, "SELECT 'a  b' , x FROM t");
            assert_eq!(
                rewrite_named("SELECT 1 /* :not_a_param  */ FROM t -- :nor_this\nWHERE a = :a", pg),
                ("SELECT 1 FROM t WHERE a = ?1".to_string(), vec!["a".to_string()])
            );
            assert_eq!(rewrite_named("  SELECT 1  ", pg).0, "SELECT 1");
            // A comment marker inside a string is text.
            same("SELECT '-- not a comment', '/* nor this */' FROM t");
            // An unclosed string is copied to the end rather than read past it.
            same("SELECT 'open  :x");
        }
    }

    #[test]
    fn sqlite_quotes_names_with_brackets_and_backticks() {
        assert_eq!(
            rewrite_named("SELECT [odd  :name], `a  :b` FROM t WHERE x = :x", false),
            ("SELECT [odd  :name], `a  :b` FROM t WHERE x = ?1".to_string(), vec!["x".to_string()])
        );
        // A backslash is an ordinary character in an SQLite string.
        assert_eq!(rewrite_named(r"SELECT 'a\' , :p", false).0, r"SELECT 'a\' , ?1");
    }

    #[test]
    fn postgres_strings_slices_and_nested_comments() {
        let pg = |sql: &str| rewrite_named(sql, true);
        // Dollar-quoted strings, with and without a tag.
        assert_eq!(pg("SELECT $$two  spaces :x$$, $tag$ a $$ :y  b $tag$, :z").0, "SELECT $$two  spaces :x$$, $tag$ a $$ :y  b $tag$, ?1");
        // `E'..'`: a backslash escapes the quote. Without the E it does not.
        assert_eq!(pg(r"SELECT E'it\'s  :x', :p").0, r"SELECT E'it\'s  :x', ?1");
        assert_eq!(pg(r"SELECT 'a\', :p").0, r"SELECT 'a\', ?1");
        // Comments nest.
        assert_eq!(pg("SELECT 1 /* a /* :b */ :c */ + :d"), ("SELECT 1 + ?1".to_string(), vec!["d".to_string()]));
        // A slice: the colon after a value separates the bounds.
        assert_eq!(
            pg("SELECT arr[1:n], arr[lo:hi], (ARRAY[1,2])[1:2] FROM t WHERE id = :id"),
            ("SELECT arr[1:n], arr[lo:hi], (ARRAY[1,2])[1:2] FROM t WHERE id = ?1".to_string(), vec!["id".to_string()])
        );
        assert_eq!(pg("SELECT arr[:lo : :hi], arr[1:(:n)] FROM t").0, "SELECT arr[?1 : ?2], arr[1:(?3)] FROM t");
        // Casts, and positional markers that are already there.
        assert_eq!(pg("SELECT :a::bigint, $1, x::text FROM t").0, "SELECT ?1::bigint, $1, x::text FROM t");
        // Operators with a question mark are not ours to touch.
        assert_eq!(pg("SELECT j ? 'k', j ?| :keys FROM t").0, "SELECT j ? 'k', j ?| ?1 FROM t");
    }

    #[test]
    fn a_list_argument_is_one_parameter_on_each_database() {
        let list = |name: &str| match name {
            "ids" => Some(Ty::Int),
            "tags" => Some(Ty::Text),
            _ => None,
        };
        let lite = |sql: &str| rewrite_query(sql, false, &list);
        let pg = |sql: &str| rewrite_query(sql, true, &list);
        assert_eq!(lite("SELECT * FROM t WHERE id IN (:ids) AND x = :x").0, "SELECT * FROM t WHERE id IN (SELECT value FROM json_each(?1)) AND x = ?2");
        assert_eq!(lite("SELECT * FROM t WHERE id in\n ( :ids )").0, "SELECT * FROM t WHERE id in ( SELECT value FROM json_each(?1) )");
        assert_eq!(lite("DELETE FROM t WHERE tag NOT IN (:tags)").0, "DELETE FROM t WHERE tag NOT IN (SELECT value FROM json_each(?1))");
        assert_eq!(pg("SELECT * FROM t WHERE id IN (:ids) AND x = :x").0, "SELECT * FROM t WHERE id = ANY(?1::bigint[]) AND x = ?2");
        assert_eq!(pg("SELECT * FROM t WHERE t.tag  NOT  IN ( :tags )").0, "SELECT * FROM t WHERE t.tag <> ALL(?1::text[] )");
        assert_eq!(pg("SELECT * FROM t WHERE id IN (:ids) OR other IN (:ids)").1, vec!["ids"]);
        // Anywhere else a list has no meaning, and the statement is not guessed at.
        for sql in ["SELECT * FROM t WHERE id = :ids", "SELECT * FROM t WHERE id IN (:ids, 3)", "SELECT * FROM t WHERE id IN (1, :ids)", "SELECT margin(:ids)"]
        {
            assert_eq!(lite(sql).2, vec!["ids"], "{sql}");
            assert_eq!(pg(sql).2, vec!["ids"], "{sql}");
        }
        assert!(lite("SELECT * FROM t WHERE id IN (:ids)").2.is_empty());
        // An argument that is not a list is untouched inside IN ( ).
        assert_eq!(pg("SELECT * FROM t WHERE id IN (:x)").0, "SELECT * FROM t WHERE id IN (?1)");
    }

    #[test]
    fn postgres_list_supports_any_all_and_optional_trailing_array_cast() {
        let list = |name: &str| match name {
            "ids" => Some(Ty::Int),
            "tags" => Some(Ty::Text),
            "uuids" => Some(Ty::Uuid),
            _ => None,
        };
        let lite = |sql: &str| rewrite_query(sql, false, &list);
        let pg = |sql: &str| rewrite_query(sql, true, &list);

        // PostgreSQL accepts ANY(:ids), ALL(:ids), and matching trailing array casts without E120 or double casts.
        for (sql, want) in [
            ("SELECT * FROM t WHERE id = ANY(:ids)", "SELECT * FROM t WHERE id = ANY(?1::bigint[])"),
            ("SELECT * FROM t WHERE id <> ALL(:ids)", "SELECT * FROM t WHERE id <> ALL(?1::bigint[])"),
            ("SELECT * FROM t WHERE id = ANY(:ids::bigint[])", "SELECT * FROM t WHERE id = ANY(?1::bigint[])"),
            ("SELECT * FROM t WHERE id <> ALL(:ids::bigint[])", "SELECT * FROM t WHERE id <> ALL(?1::bigint[])"),
            ("SELECT * FROM t WHERE id = ANY( :ids :: int8[] )", "SELECT * FROM t WHERE id = ANY( ?1 :: int8[] )"),
            ("SELECT * FROM t WHERE tag = ANY(:tags::text[])", "SELECT * FROM t WHERE tag = ANY(?1::text[])"),
            ("SELECT * FROM t WHERE tag <> ALL(:tags::varchar[])", "SELECT * FROM t WHERE tag <> ALL(?1::varchar[])"),
            ("SELECT * FROM t WHERE uid = ANY(:uuids::uuid[])", "SELECT * FROM t WHERE uid = ANY(?1::uuid[])"),
            ("SELECT * FROM t WHERE uid <> ALL(:uuids)", "SELECT * FROM t WHERE uid <> ALL(?1::uuid[])"),
            ("SELECT * FROM t WHERE id IN (:ids::bigint[])", "SELECT * FROM t WHERE id = ANY(?1::bigint[])"),
            ("SELECT * FROM t WHERE tag NOT IN (:tags::text[])", "SELECT * FROM t WHERE tag <> ALL(?1::text[])"),
        ] {
            let (out, order, misused) = pg(sql);
            assert!(misused.is_empty(), "unexpected E120 for {sql}: {misused:?}");
            assert_eq!(out, want, "{sql}");
            assert_eq!(order.len(), 1, "{sql}");
        }

        // Mismatched or non-array casts, and extra arguments inside parens, still trigger E120 on PostgreSQL.
        for bad in [
            "SELECT * FROM t WHERE id = ANY(:ids::text[])",
            "SELECT * FROM t WHERE tag = ANY(:tags::bigint[])",
            "SELECT * FROM t WHERE uid = ANY(:uuids::text[])",
            "SELECT * FROM t WHERE id = ANY(:ids::bigint)",
            "SELECT * FROM t WHERE id <> ALL(:ids::bigint[], 3)",
        ] {
            let (_, _, misused) = pg(bad);
            assert_eq!(misused.len(), 1, "expected E120 for {bad}");
        }

        // SQLite cleanly rejects ANY, ALL, and PostgreSQL casts with E120.
        for bad in [
            "SELECT * FROM t WHERE id = ANY(:ids)",
            "SELECT * FROM t WHERE id <> ALL(:ids)",
            "SELECT * FROM t WHERE id = ANY(:ids::bigint[])",
            "SELECT * FROM t WHERE id <> ALL(:ids::bigint[])",
            "SELECT * FROM t WHERE id IN (:ids::bigint[])",
        ] {
            let (_, _, misused) = lite(bad);
            assert_eq!(misused, vec!["ids"], "expected SQLite E120 for {bad}");
        }
    }

    #[test]
    fn a_name_defined_by_with_is_not_a_table_read() {
        let d = Describer::new("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);").unwrap();
        let effects = |sql: &str| {
            let mut q = Query {
                name: "q".into(),
                sql: sql.into(),
                args: Vec::new(),
                lists: BTreeSet::new(),
                returns: Returns::Scalar(Ty::Int, false),
                row_type: None,
                cols_override: BTreeMap::new(),
                allow_scan: true,
                custom_plan: false,
                shared_source: None,
                positional: String::new(),
                order: Vec::new(),
                cols: Vec::new(),
                reads: BTreeSet::new(),
                writes: BTreeSet::new(),
            };
            let mut diags = Diags::default();
            d.describe(&mut q, "spec.toml", &mut diags);
            assert!(diags.ok(), "{:?}", diags.list);
            (q.reads.into_iter().collect::<Vec<_>>(), q.writes.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(effects("WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < 5) SELECT COUNT(*) FROM c"), (vec![], vec![]));
        assert_eq!(effects("WITH recent AS (SELECT id FROM notes WHERE id > 3) SELECT COUNT(*) FROM recent"), (vec!["notes".to_string()], vec![]));
    }

    /// What "tables written" means on SQLite, pinned down: the tables the statement names and
    /// the tables a trigger it fires writes. Not the rows a foreign key's action changes.
    #[test]
    fn effects_count_triggers_but_not_foreign_key_actions() {
        let d = Describer::new(
            "CREATE TABLE invoices (id INTEGER PRIMARY KEY, total INTEGER NOT NULL);
             CREATE TABLE lines (id INTEGER PRIMARY KEY, invoice_id INTEGER NOT NULL REFERENCES invoices (id) ON DELETE CASCADE);
             CREATE INDEX lines_invoice ON lines (invoice_id);
             CREATE TABLE audit (id INTEGER PRIMARY KEY, what TEXT NOT NULL);
             CREATE TRIGGER invoices_gone AFTER DELETE ON invoices BEGIN INSERT INTO audit (what) VALUES ('invoice deleted'); END;",
        )
        .unwrap();
        let mut q = Query {
            name: "remove".into(),
            sql: "DELETE FROM invoices WHERE id = :id".into(),
            args: vec![("id".into(), Ty::Int, false)],
            lists: BTreeSet::new(),
            returns: Returns::Exec,
            row_type: None,
            cols_override: BTreeMap::new(),
            allow_scan: false,
            custom_plan: false,
            shared_source: None,
            positional: String::new(),
            order: Vec::new(),
            cols: Vec::new(),
            reads: BTreeSet::new(),
            writes: BTreeSet::new(),
        };
        let mut diags = Diags::default();
        d.describe(&mut q, "spec.toml", &mut diags);
        assert!(diags.ok(), "{:?}", diags.list);
        // `audit` through the trigger; `lines`, which the cascade empties, is not there.
        assert_eq!(q.writes.iter().map(String::as_str).collect::<Vec<_>>(), ["audit", "invoices"]);
    }

    #[test]
    fn join_sides_follow_the_from_clause() {
        let tables = |t: &str| -> Option<(String, Vec<String>)> {
            match t.to_ascii_lowercase().as_str() {
                "users" => Some(("users".into(), vec!["id".into(), "email".into()])),
                "teams" => Some(("teams".into(), vec!["id".into(), "name".into()])),
                _ => None,
            }
        };
        let n = |sql: &str, n: usize| join_sides(sql, n, &tables).map(|v| v.iter().map(|s| s.as_ref().map(|s| s.nullable)).collect::<Vec<_>>());
        assert_eq!(n("SELECT u.email, t.name FROM users u LEFT JOIN teams t ON t.id = u.id", 2), Some(vec![Some(false), Some(true)]));
        assert_eq!(n("SELECT u.email, t.name FROM users u RIGHT JOIN teams t ON t.id = u.id", 2), Some(vec![Some(true), Some(false)]));
        assert_eq!(n("SELECT u.email, t.name FROM \"users\" u FULL JOIN teams AS t ON t.id = u.id", 2), Some(vec![Some(true), Some(true)]));
        // `left(...)` in a condition is a function, not a join.
        assert_eq!(n("SELECT u.email, t.name FROM users u JOIN teams t ON left(t.name, 1) = u.email WHERE u.id = $1", 2), Some(vec![Some(false), Some(false)]));
        // A join in parentheses on the side that may be missing.
        assert_eq!(
            n("SELECT u.email, t.name FROM users u LEFT JOIN (teams t JOIN users w ON w.id = t.id) ON t.id = u.id", 2),
            Some(vec![Some(false), Some(true)])
        );
        // A comma join, a function's rows and an expression.
        assert_eq!(
            n("SELECT u.email, j.value, t.name || 'x' AS x FROM users u, json_each(?1) j LEFT JOIN teams t ON true", 3),
            Some(vec![Some(false), None, None])
        );
        // Not read: a compound statement, and `*` over `USING`, whose columns are merged.
        assert_eq!(n("SELECT email FROM users LEFT JOIN teams t ON true UNION SELECT name FROM teams", 1), None);
        assert_eq!(n("SELECT * FROM users LEFT JOIN teams USING (id)", 3), None);
        assert_eq!(n("INSERT INTO users (email) VALUES ('a') RETURNING id", 1), None);
        // The column without a side, or of another table than the database says, keeps the old rule.
        let sides = join_sides("SELECT u.email FROM users u LEFT JOIN teams t ON true", 1, &tables);
        assert!(!join_nullable(sides.as_deref(), 0, Some("users"), true));
        assert!(join_nullable(sides.as_deref(), 0, Some("teams"), true));
        assert!(join_nullable(None, 0, Some("users"), true));
        assert!(!join_nullable(None, 0, Some("users"), false));
    }

    #[test]
    fn an_outer_join_is_seen_however_it_is_spaced() {
        assert!(has_outer_join("SELECT a FROM t LEFT JOIN u ON u.id = t.id"));
        assert!(has_outer_join("SELECT a FROM (SELECT 1 AS id) x\nLEFT\tJOIN u ON true"));
        assert!(has_outer_join("SELECT a FROM (t)LEFT JOIN u ON true"));
        assert!(has_outer_join("select a from t full outer join u on true"));
        assert!(!has_outer_join("SELECT 'LEFT JOIN' FROM t"));
        assert!(!has_outer_join("SELECT leftover, \"LEFT\" FROM t JOIN u ON true"));
        // The string functions of the same name.
        assert!(!has_outer_join("SELECT left(name, 2), RIGHT (name, 1) FROM t"));
    }

    #[test]
    fn sqlite_check_cache_reuses_clean_results_invalidates_on_change_and_never_caches_errors() {
        let dir = std::env::temp_dir().join(format!("kumi-sql-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kumi.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(dir.join("schema.sql"), "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n").unwrap();
        let sc = dir.join("scripts/items/get");
        std::fs::create_dir_all(&sc).unwrap();
        let spec_toml = r#"
kind = "page"
route = "GET /items/:id"
actor = "public"
doc = "Show an item."
[input]
id = { type = "int", min = 1 }
[output]
item = "row:one"
[effects]
read = ["items"]
[query.one]
sql = "SELECT id, name FROM items WHERE id = :id"
args = { id = "int" }
returns = "one"
[[example]]
name = "gets an item"
seed = "INSERT INTO items (id, name) VALUES (1, 'a');"
input = { id = 1 }
ok = {}
"#;
        std::fs::write(sc.join("spec.toml"), spec_toml).unwrap();
        std::fs::write(sc.join("body.rs"), "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { item: cx.db.one(input.id)? }) }\n")
            .unwrap();
        std::fs::write(sc.join("view.html"), "<p>{{ item.name }}</p>\n").unwrap();

        let load_and_check = || {
            let mut d = Diags::default();
            let mut app = crate::spec::load(&dir, &mut d).unwrap();
            assert!(d.ok(), "{:?}", d.list);
            check(&mut app, &BTreeSet::new(), &mut d);
            (app, d)
        };
        // First check populates `.kumi/sql-cache.json`.
        let (app1, d1) = load_and_check();
        assert!(d1.ok(), "{:?}", d1.list);
        assert!(dir.join(".kumi/sql-cache.json").is_file());
        // Second check hits the cache and yields identical query metadata.
        let (app2, d2) = load_and_check();
        assert!(d2.ok(), "{:?}", d2.list);
        assert_eq!(app1.specs[0].queries[0].positional, app2.specs[0].queries[0].positional);
        assert_eq!(app1.specs[0].queries[0].cols.len(), app2.specs[0].queries[0].cols.len());
        assert_eq!(app1.specs[0].queries[0].reads, app2.specs[0].queries[0].reads);
        // Labels alone can share a description, but a page and an action cannot.
        let mut renamed = app1.specs[0].clone();
        renamed.id = "items/another".into();
        renamed.file = "scripts/items/another/spec.toml".into();
        let key = super::cache::spec_hash(&app1.specs[0]);
        assert_eq!(key, super::cache::spec_hash(&renamed));
        renamed.kind = crate::spec::Kind::Action;
        assert_ne!(key, super::cache::spec_hash(&renamed));
        // Editing the SQL to a bad column invalidates the entry and reports E101 every time (never cached).
        std::fs::write(sc.join("spec.toml"), spec_toml.replace("SELECT id, name", "SELECT id, missing_col")).unwrap();
        for _ in 0..2 {
            let (_, derr) = load_and_check();
            assert!(derr.list.iter().any(|x| x.code == "E101"), "{:?}", derr.list);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sqlite_returns_id_accepts_returning_id_and_rejects_non_int_or_multi() {
        let dir = std::env::temp_dir().join(format!("kumi-sql-ret-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sc = dir.join("scripts/items/add");
        std::fs::create_dir_all(&sc).unwrap();
        std::fs::write(dir.join("kumi.toml"), "name = \"t\"\n").unwrap();
        std::fs::write(dir.join("schema.sql"), "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n").unwrap();
        std::fs::write(sc.join("body.rs"), "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { id: cx.db.add(&input.name)? }) }\n")
            .unwrap();
        let make_spec = |sql: &str| {
            format!(
                "kind = \"action\"\nroute = \"POST /items\"\nactor = \"public\"\n[input]\nname = {{ type = \"text\", max = 40 }}\n[output]\nid = \"int\"\n[effects]\nwrite = [\"items\"]\n[query.add]\nsql = \"{sql}\"\nargs = {{ name = \"text\" }}\nreturns = \"id\"\n[[example]]\nname = \"ok\"\nanonymous = true\ninput = {{ name = \"a\" }}\nok = {{ id = 1 }}\n"
            )
        };
        let run_check = |sql: &str| {
            std::fs::write(sc.join("spec.toml"), make_spec(sql)).unwrap();
            let mut d = Diags::default();
            let mut app = crate::spec::load(&dir, &mut d).unwrap();
            assert!(d.ok(), "{:?}", d.list);
            check(&mut app, &BTreeSet::new(), &mut d);
            d
        };
        assert!(run_check("INSERT INTO items (name) VALUES (:name)").ok());
        assert!(run_check("INSERT INTO items (name) VALUES (:name) RETURNING id").ok());
        let bad_col = run_check("INSERT INTO items (name) VALUES (:name) RETURNING name");
        assert!(bad_col.list.iter().any(|x| x.code == "E107" && x.msg.contains("not an integer")), "{:?}", bad_col.list);
        let multi = run_check("INSERT INTO items (name) VALUES (:name) RETURNING id, name");
        assert!(multi.list.iter().any(|x| x.code == "E107" && x.msg.contains("returns 2")), "{:?}", multi.list);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
