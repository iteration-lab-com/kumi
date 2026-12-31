//! The data browser: the app's tables, their rows, and the forms that add, change and delete
//! a row. Also the audit trail every change made through the dashboard leaves.
//!
//! A table or column named in a request is only ever compared with the names the database's
//! own catalog returned; what goes into SQL is the catalog's spelling, quoted. Values are bound
//! as parameters. The same statements run on SQLite and PostgreSQL; only reading the catalog
//! differs.
use super::ui::{self, e, u};
use super::{Cx, Fail, Fields};
use crate::db::{Conn, DbError, Dialect, Val};
use crate::http::Resp;
use crate::json::{self, Json};

/// Rows on one page.
const PAGE: usize = 50;
/// Paging stops this many rows in; beyond it a filter is the way to a row.
const MAX_OFFSET: usize = 100_000;
/// Rows are counted up to this many; a larger table reads "10,000+".
const COUNT_CAP: i64 = 10_000;

/// How a column's values are read from a form and shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Int,
    Bool,
    Text,
    /// Dates, decimals, JSON and the rest: text as the database writes it.
    Other,
}

#[derive(Debug, Clone)]
pub struct Col {
    pub name: String,
    /// The type as the database states it.
    pub ty: String,
    pub notnull: bool,
    /// The default as SQL text.
    pub default: Option<String>,
    pub pk: bool,
    /// The database assigns a value when none is given (a row id, an identity, a sequence).
    pub auto: bool,
    /// Computed by the database: never written.
    pub generated: bool,
    pub kind: Kind,
}

#[derive(Debug, Clone)]
pub struct Table {
    pub name: String,
    pub cols: Vec<Col>,
}

impl Table {
    pub fn pk(&self) -> Vec<&Col> {
        self.cols.iter().filter(|c| c.pk).collect()
    }
    fn col(&self, name: &str) -> Option<&Col> {
        self.cols.iter().find(|c| c.name == name)
    }
}

/// The runtime's own tables. The dashboard shows them and never writes them through a form.
pub fn is_system(name: &str) -> bool {
    name.starts_with("kumi_")
}

/// `name` as a quoted identifier, in either dialect.
pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn text_of(v: &Val) -> String {
    match v {
        Val::Text(s) => s.clone(),
        Val::Int(n) => n.to_string(),
        Val::Float(f) => f.to_string(),
        Val::Null => String::new(),
    }
}

fn int_of(v: &Val) -> i64 {
    if let Val::Int(n) = v { *n } else { 0 }
}

/// Every table the app's connection sees, by name, with PostgreSQL's id for it.
pub fn table_names(conn: &mut dyn Conn, d: Dialect) -> Result<Vec<(String, i64)>, DbError> {
    let sql = match d {
        Dialect::Sqlite => "SELECT name, 0 FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        Dialect::Postgres => {
            "SELECT c.relname, c.oid FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relkind IN ('r', 'p') AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND pg_catalog.pg_table_is_visible(c.oid) ORDER BY c.relname"
        }
    };
    Ok(conn.query(sql, &[])?.iter().map(|r| (text_of(&r[0]), int_of(&r[1]))).collect())
}

/// The table called exactly `name`, read from the catalog. `None` when there is none.
pub fn describe(conn: &mut dyn Conn, d: Dialect, name: &str) -> Result<Option<Table>, DbError> {
    let Some((name, oid)) = table_names(conn, d)?.into_iter().find(|(n, _)| n == name) else { return Ok(None) };
    let mut cols = Vec::new();
    match d {
        Dialect::Sqlite => {
            let rows = conn.query("SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?1)", &[Val::Text(name.clone())])?;
            let keys = rows.iter().filter(|r| int_of(&r[4]) > 0).count();
            for r in &rows {
                // 1 is a virtual table's hidden column; 2 and 3 are generated columns.
                let hidden = int_of(&r[5]);
                if hidden == 1 {
                    continue;
                }
                let ty = text_of(&r[1]);
                let upper = ty.to_ascii_uppercase();
                let pk = int_of(&r[4]) > 0;
                // SQLite's own rule: a type with INT in it holds integers.
                let kind = if upper.contains("INT") {
                    Kind::Int
                } else if upper.is_empty() || ["CHAR", "CLOB", "TEXT"].iter().any(|t| upper.contains(t)) {
                    Kind::Text
                } else {
                    Kind::Other
                };
                cols.push(Col {
                    name: text_of(&r[0]),
                    notnull: pk || int_of(&r[2]) != 0,
                    default: if r[3] == Val::Null { None } else { Some(text_of(&r[3])) },
                    pk,
                    // A lone INTEGER PRIMARY KEY is the row id.
                    auto: pk && keys == 1 && upper == "INTEGER",
                    generated: hidden >= 2,
                    kind,
                    ty,
                });
            }
        }
        Dialect::Postgres => {
            let rows = conn.query(
                "SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), a.attnotnull, pg_catalog.pg_get_expr(d.adbin, d.adrelid), \
                 EXISTS (SELECT 1 FROM pg_catalog.pg_index i WHERE i.indrelid = a.attrelid AND i.indisprimary AND a.attnum = ANY (i.indkey)), \
                 a.attidentity, a.attgenerated \
                 FROM pg_catalog.pg_attribute a LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
                 WHERE a.attrelid = ?1 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
                &[Val::Int(oid)],
            )?;
            for r in &rows {
                let ty = text_of(&r[1]);
                let default = if r[3] == Val::Null { None } else { Some(text_of(&r[3])) };
                let (identity, generated) = (text_of(&r[5]), text_of(&r[6]));
                let (identity, generated) = (identity.trim_matches('\0'), generated.trim_matches('\0'));
                let kind = match ty.as_str() {
                    "smallint" | "integer" | "bigint" => Kind::Int,
                    "boolean" => Kind::Bool,
                    t if t == "text" || t == "name" || t == "citext" || t.starts_with("character") => Kind::Text,
                    _ => Kind::Other,
                };
                cols.push(Col {
                    name: text_of(&r[0]),
                    notnull: int_of(&r[2]) != 0,
                    pk: int_of(&r[4]) != 0,
                    auto: !identity.is_empty() || default.as_deref().is_some_and(|x| x.contains("nextval(")),
                    // An identity column declared ALWAYS takes no value from an INSERT either.
                    generated: !generated.is_empty() || identity == "a",
                    default: if generated.is_empty() { default } else { None },
                    kind,
                    ty,
                });
            }
        }
    }
    Ok(Some(Table { name, cols }))
}

/// The columns to read. On SQLite any column may hold a blob, which the driver cannot return:
/// it is read as a note of its size instead.
fn select_list(t: &Table, d: Dialect) -> String {
    let one = |c: &Col| {
        let q = quote(&c.name);
        match d {
            Dialect::Sqlite => format!("CASE WHEN typeof({q}) = 'blob' THEN '[blob, ' || length({q}) || ' bytes]' ELSE {q} END"),
            Dialect::Postgres => q,
        }
    };
    t.cols.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// A value as a form shows it. `None` for NULL.
fn plain(v: &Val, c: &Col) -> Option<String> {
    match v {
        Val::Null => None,
        Val::Int(n) if c.kind == Kind::Bool => Some(if *n != 0 { "true" } else { "false" }.to_string()),
        Val::Int(n) => Some(n.to_string()),
        Val::Float(f) => Some(f.to_string()),
        Val::Text(s) => Some(s.clone()),
    }
}

fn val_json(out: &mut String, v: &Val, kind: Kind) {
    match v {
        Val::Null => out.push_str("null"),
        Val::Int(n) if kind == Kind::Bool => out.push_str(if *n != 0 { "true" } else { "false" }),
        Val::Int(n) => out.push_str(&n.to_string()),
        Val::Float(f) => json::float_into(out, *f),
        Val::Text(s) => json::str_into(out, s),
    }
}

/// `{"column": value, ...}` for the audit trail.
fn object_json<'a>(pairs: impl Iterator<Item = (&'a Col, &'a Val)>) -> String {
    let mut out = String::from("{");
    for (i, (c, v)) in pairs.enumerate() {
        if i > 0 {
            out.push(',');
        }
        json::str_into(&mut out, &c.name);
        out.push(':');
        val_json(&mut out, v, c.kind);
    }
    out.push('}');
    out
}

fn row_json(t: &Table, row: &[Val]) -> String {
    object_json(t.cols.iter().zip(row))
}

fn key_json(t: &Table, key: &[Val]) -> String {
    object_json(t.pk().into_iter().zip(key))
}

/// Text from a form as a value for `col`.
fn to_val(col: &Col, raw: &str, d: Dialect) -> Result<Val, Fail> {
    Ok(match col.kind {
        Kind::Int => match raw.trim().parse::<i64>() {
            Ok(n) => Val::Int(n),
            // SQLite would store the text as it is; PostgreSQL refuses it with its own words.
            Err(_) if d == Dialect::Sqlite => {
                return Err(Fail::Refused(format!("{}: `{}` is not a whole number, and the column is {}.", col.name, ui::clip(raw, 60), col.ty)));
            }
            Err(_) => Val::Text(raw.to_string()),
        },
        Kind::Bool => match raw.trim() {
            "true" | "t" | "1" => Val::Int(1),
            "false" | "f" | "0" => Val::Int(0),
            _ => Val::Text(raw.to_string()),
        },
        // A browser sends a line break in a text box as CR LF.
        Kind::Text => Val::Text(raw.replace("\r\n", "\n")),
        Kind::Other => Val::Text(raw.to_string()),
    })
}

/// What a form field means for `col`. `None`: leave the column out, so the database fills it in
/// (when adding a row only).
fn field_val(col: &Col, raw: &str, null_when_empty: bool, inserting: bool, d: Dialect) -> Result<Option<Val>, Fail> {
    if !raw.is_empty() {
        return to_val(col, raw, d).map(Some);
    }
    if inserting && (col.default.is_some() || col.auto) {
        return Ok(None);
    }
    if !col.notnull && (col.kind != Kind::Text || null_when_empty) {
        return Ok(Some(Val::Null));
    }
    if col.kind == Kind::Text {
        return Ok(Some(Val::Text(String::new())));
    }
    Err(Fail::Refused(format!("{} needs a value: it is {} and may not be NULL.", col.name, col.ty)))
}

/// `"a" = ?n AND "b" = ?n+1` over the primary key, numbering parameters from `first`.
fn where_key(t: &Table, first: usize) -> String {
    t.pk().iter().enumerate().map(|(i, c)| format!("{} = ?{}", quote(&c.name), first + i)).collect::<Vec<_>>().join(" AND ")
}

/// The primary-key values a request names in its `k.<column>` fields.
fn key_of(t: &Table, f: &Fields, d: Dialect) -> Result<Vec<Val>, Fail> {
    let pk = t.pk();
    if pk.is_empty() {
        return Err(Fail::Refused(format!(
            "{} has no primary key, so the dashboard cannot point at one of its rows. It can add rows, not change or delete them.",
            t.name
        )));
    }
    pk.iter()
        .map(|c| match f.raw(&format!("k.{}", c.name)) {
            Some(raw) => to_val(c, raw, d),
            None => Err(Fail::Refused(format!("the request does not say which row: `k.{}` is missing.", c.name))),
        })
        .collect()
}

/// `&k.<column>=<value>` for each key column, for links to a row.
fn key_query(t: &Table, key: &[Val]) -> String {
    t.pk().iter().zip(key).map(|(c, v)| format!("&k.{}={}", u(&c.name), u(&plain(v, c).unwrap_or_default()))).collect()
}

/// A row's key, out of the whole row.
fn key_from_row(t: &Table, row: &[Val]) -> Vec<Val> {
    t.cols.iter().zip(row).filter(|(c, _)| c.pk).map(|(_, v)| v.clone()).collect()
}

fn fetch(conn: &mut dyn Conn, t: &Table, d: Dialect, key: &[Val]) -> Result<Option<Vec<Val>>, DbError> {
    let sql = format!("SELECT {} FROM {} WHERE {} LIMIT 1", select_list(t, d), quote(&t.name), where_key(t, 1));
    Ok(conn.query(&sql, key)?.into_iter().next())
}

fn table_of(conn: &mut dyn Conn, d: Dialect, name: Option<&str>) -> Result<Table, Fail> {
    let name = name.ok_or_else(|| Fail::Refused("the request names no table (`t`).".into()))?;
    describe(conn, d, name)?.ok_or_else(|| Fail::Missing(format!("There is no table named {}.", ui::clip(name, 80))))
}

fn writable(t: &Table) -> Result<(), Fail> {
    if is_system(&t.name) {
        return Err(Fail::Forbidden(format!("{} belongs to the runtime. The dashboard shows it and does not change it.", t.name)));
    }
    Ok(())
}

fn fail(cx: &Cx, f: &Fail) -> Resp {
    ui::problem(cx, f.status(), f.text())
}

/// Rows of `from` (a quoted table, with a WHERE clause if any), counted no further than the cap.
fn count(conn: &mut dyn Conn, from: &str, args: &[Val]) -> Result<i64, DbError> {
    let rows = conn.query(&format!("SELECT COUNT(*) FROM (SELECT 1 FROM {from} LIMIT {}) AS counted", COUNT_CAP + 1), args)?;
    Ok(rows.first().and_then(|r| r.first()).map_or(0, int_of))
}

fn count_text(n: i64) -> String {
    if n > COUNT_CAP { format!("{}+", ui::num(COUNT_CAP)) } else { ui::num(n) }
}

// ---------------------------------------------------------------- the audit trail

/// One row per change made through the dashboard. Created the first time one is made; the
/// statement is the same in every dialect, which is why ids are counted here and not by the
/// database.
const AUDIT: &str = "CREATE TABLE IF NOT EXISTS kumi_audit (id BIGINT PRIMARY KEY, at_ms BIGINT NOT NULL, actor_id BIGINT, actor_role TEXT, \
                     action TEXT NOT NULL, tbl TEXT NOT NULL, row_key TEXT NOT NULL, before_json TEXT, after_json TEXT)";

/// Record a change, inside the transaction that makes it: who, what, which row, and the row
/// before and after as JSON.
pub fn record(conn: &mut dyn Conn, cx: &Cx, action: &str, table: &str, key: &str, before: Option<&str>, after: Option<&str>) -> Result<(), DbError> {
    conn.batch(AUDIT)?;
    let next = conn.query("SELECT COALESCE(MAX(id), 0) + 1 FROM kumi_audit", &[])?.first().and_then(|r| r.first()).map_or(1, int_of);
    conn.exec(
        "INSERT INTO kumi_audit (id, at_ms, actor_id, actor_role, action, tbl, row_key, before_json, after_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        &[
            Val::Int(next),
            Val::Int(cx.now_ms),
            cx.actor.as_ref().map(|a| a.id).into(),
            cx.actor.as_ref().map(|a| a.role.as_str()).into(),
            action.into(),
            table.into(),
            key.into(),
            before.into(),
            after.into(),
        ],
    )?;
    Ok(())
}

/// What an audit row changed, in a line: the columns that differ for an update, the row for
/// an insert or a delete.
fn change_summary(before: Option<&str>, after: Option<&str>) -> String {
    let parse = |t: Option<&str>| t.and_then(|t| json::parse(t).ok());
    let show = |j: &Json| e(&ui::clip(&j.to_text(), 60));
    match (parse(before), parse(after)) {
        (Some(Json::Obj(b)), Some(Json::Obj(a))) => {
            let mut parts = Vec::new();
            for (k, new) in &a {
                match b.iter().find(|(bk, _)| bk == k) {
                    Some((_, old)) if old == new => {}
                    Some((_, old)) => parts.push(format!("<b>{}</b>: {} → {}", e(k), show(old), show(new))),
                    None => parts.push(format!("<b>{}</b>: {}", e(k), show(new))),
                }
            }
            parts.join("<br>")
        }
        (None, Some(j)) | (Some(j), None) => e(&ui::clip(&j.to_text(), 160)),
        _ => String::new(),
    }
}

pub fn audit(cx: &Cx) -> Resp {
    let d = cx.s.backend.dialect();
    let (table, before) = (cx.query.get("t"), cx.query.int("before"));
    let read = cx.read(|conn| {
        if !table_names(conn, d)?.iter().any(|(n, _)| n == "kumi_audit") {
            return Ok(Vec::new());
        }
        let (mut sql, mut args) =
            (String::from("SELECT id, at_ms, actor_id, actor_role, action, tbl, row_key, before_json, after_json FROM kumi_audit"), Vec::new());
        if let Some(t) = table {
            args.push(Val::from(t));
            sql.push_str(" WHERE tbl = ?1");
        }
        if let Some(id) = before {
            args.push(Val::Int(id));
            sql.push_str(&format!(" {} id < ?{}", if args.len() == 1 { "WHERE" } else { "AND" }, args.len()));
        }
        sql.push_str(&format!(" ORDER BY id DESC LIMIT {}", PAGE + 1));
        Ok(conn.query(&sql, &args)?)
    });
    let rows = match read {
        Ok(r) => r,
        Err(f) => return fail(cx, &f),
    };
    let mut h =
        String::from("<h1>Audit trail</h1><p class=\"sub\">Every change made through this dashboard: who, when, which row, and the row before and after.");
    if let Some(t) = table {
        h.push_str(&format!(" Showing <b>{}</b> only. <a href=\"/_kumi/audit\">Show all</a>", e(t)));
    }
    h.push_str("</p>");
    if rows.is_empty() {
        h.push_str(&ui::empty(if before.is_some() { "No older changes." } else { "No changes have been made through the dashboard yet." }));
        return ui::page(cx, "audit", "Audit trail", &h);
    }
    h.push_str("<div class=\"scroll\"><table><tr><th>When</th><th>Who</th><th>What</th><th>Table</th><th>Row</th><th>Change</th></tr>");
    for r in rows.iter().take(PAGE) {
        let who = match (&r[2], &r[3]) {
            (Val::Int(id), role) => format!("#{id} {}", e(&text_of(role))),
            _ => "<span class=\"dim\">development mode</span>".to_string(),
        };
        let action = text_of(&r[4]);
        let class = match action.as_str() {
            "insert" => "ok",
            "delete" | "job.delete" => "bad",
            _ => "warn",
        };
        let tbl = text_of(&r[5]);
        let (b, a) = (if let Val::Text(t) = &r[7] { Some(t.as_str()) } else { None }, if let Val::Text(t) = &r[8] { Some(t.as_str()) } else { None });
        let mut full = String::new();
        for (label, j) in [("before", b), ("after", a)] {
            if let Some(j) = j {
                full.push_str(&format!("<pre>{label} {}</pre>", e(j)));
            }
        }
        h.push_str(&format!(
            "<tr><td>{}</td><td>{who}</td><td>{}</td><td><a href=\"/_kumi/data/rows?t={}\">{}</a></td><td class=\"m\">{}</td><td class=\"w\">{}<details><summary>Whole row</summary>{full}</details></td></tr>",
            ui::when(cx.now_ms, int_of(&r[1])),
            ui::badge(class, &action),
            u(&tbl),
            e(&tbl),
            e(&ui::clip(&text_of(&r[6]), 60)),
            change_summary(b, a),
        ));
    }
    h.push_str("</table></div>");
    if rows.len() > PAGE {
        let last = int_of(&rows[PAGE - 1][0]);
        let t = table.map(|t| format!("t={}&amp;", u(t))).unwrap_or_default();
        h.push_str(&format!("<p class=\"pager\"><a href=\"/_kumi/audit?{t}before={last}\">Older changes ›</a></p>"));
    }
    ui::page(cx, "audit", "Audit trail", &h)
}

// ---------------------------------------------------------------- tables and rows

pub fn tables(cx: &Cx) -> Resp {
    let d = cx.s.backend.dialect();
    let read = cx.read(|conn| {
        let mut out = Vec::new();
        for (name, _) in table_names(conn, d)? {
            let Some(t) = describe(conn, d, &name)? else { continue };
            let rows = count(conn, &quote(&name), &[])?;
            out.push((t, rows));
        }
        Ok(out)
    });
    let all = match read {
        Ok(a) => a,
        Err(f) => return fail(cx, &f),
    };
    let section = |h: &mut String, system: bool| {
        let mine: Vec<&(Table, i64)> = all.iter().filter(|(t, _)| is_system(&t.name) == system).collect();
        if mine.is_empty() {
            h.push_str(&ui::empty("The app has no tables."));
            return;
        }
        h.push_str("<div class=\"scroll\"><table><tr><th>Table</th><th class=\"n\">Rows</th><th class=\"n\">Columns</th><th>Primary key</th></tr>");
        for (t, rows) in mine {
            let pk = t.pk().iter().map(|c| e(&c.name)).collect::<Vec<_>>().join(", ");
            h.push_str(&format!(
                "<tr><td><a href=\"/_kumi/data/rows?t={}\">{}</a></td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td></tr>",
                u(&t.name),
                e(&t.name),
                count_text(*rows),
                t.cols.len(),
                if pk.is_empty() { "<span class=\"dim\">none</span>".to_string() } else { pk }
            ));
        }
        h.push_str("</table></div>");
    };
    let mut h = format!("<h1>Data</h1><p class=\"sub\">The tables of {}, in its {} database.</p>", e(cx.s.app.name), e(cx.s.app.database));
    section(&mut h, false);
    h.push_str("<h2>Runtime tables</h2><p class=\"sub\">The framework's own: the job queue, the mail outbox, schedules, the call log, migrations and the audit trail. Read-only here.</p>");
    section(&mut h, true);
    ui::page(cx, "data", "Data", &h)
}

/// The filters a rows page offers: the code in the address, and what the choice reads.
const OPS: &[(&str, &str)] =
    &[("eq", "="), ("ne", "≠"), ("contains", "contains"), ("starts", "starts with"), ("gt", ">"), ("lt", "<"), ("null", "is NULL"), ("notnull", "is not NULL")];

fn like(q: &str) -> String {
    q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// A filter on one column as a WHERE condition with its parameter.
fn filter_sql(col: &Col, op: &str, q: &str, d: Dialect) -> Result<(String, Vec<Val>), Fail> {
    let c = quote(&col.name);
    Ok(match op {
        "eq" => (format!("{c} = ?1"), vec![to_val(col, q, d)?]),
        "ne" => (format!("{c} <> ?1"), vec![to_val(col, q, d)?]),
        "gt" => (format!("{c} > ?1"), vec![to_val(col, q, d)?]),
        "lt" => (format!("{c} < ?1"), vec![to_val(col, q, d)?]),
        "contains" => (format!("LOWER(CAST({c} AS TEXT)) LIKE LOWER(?1) ESCAPE '\\'"), vec![Val::Text(format!("%{}%", like(q)))]),
        "starts" => (format!("LOWER(CAST({c} AS TEXT)) LIKE LOWER(?1) ESCAPE '\\'"), vec![Val::Text(format!("{}%", like(q)))]),
        "null" => (format!("{c} IS NULL"), Vec::new()),
        "notnull" => (format!("{c} IS NOT NULL"), Vec::new()),
        other => return Err(Fail::Refused(format!("`{}` is not a filter the dashboard knows.", ui::clip(other, 40)))),
    })
}

/// What a rows page shows, as its address states it.
struct View<'a> {
    t: &'a Table,
    sort: Option<&'a Col>,
    filter: Option<(&'a Col, &'a str, &'a str)>,
}

impl View<'_> {
    /// The address of this view with another sort or page.
    fn url(&self, sort: Option<(&Col, bool)>, page: usize) -> String {
        let mut url = format!("/_kumi/data/rows?t={}", u(&self.t.name));
        if let Some((c, desc)) = sort {
            url.push_str(&format!("&sort={}{}", u(&c.name), if desc { "&dir=desc" } else { "" }));
        }
        if let Some((c, op, q)) = self.filter {
            url.push_str(&format!("&col={}&op={}&q={}", u(&c.name), u(op), u(q)));
        }
        if page > 1 {
            url.push_str(&format!("&page={page}"));
        }
        url
    }
}

pub fn rows(cx: &Cx) -> Resp {
    let d = cx.s.backend.dialect();
    let q = &cx.query;
    let read = cx.read(|conn| {
        let t = table_of(conn, d, q.get("t"))?;
        let column = |name: &str| t.col(name).cloned().ok_or_else(|| Fail::Refused(format!("{} has no column named {}.", t.name, ui::clip(name, 80))));
        let sort = q.get("sort").map(column).transpose()?;
        let filter_col = match (q.get("col"), q.get("op")) {
            (Some(c), Some(_)) => Some(column(c)?),
            _ => None,
        };
        let (op, value) = (q.get("op").unwrap_or(""), q.raw("q").unwrap_or(""));
        let page = q.int("page").unwrap_or(1).clamp(1, i64::from(u32::MAX)) as usize;
        if (page - 1) * PAGE > MAX_OFFSET {
            return Err(Fail::Refused(format!("Paging stops {} rows in. Use the filter to get to a row further down.", ui::num(MAX_OFFSET as i64))));
        }
        let (mut from, mut args) = (quote(&t.name), Vec::new());
        if let Some(c) = &filter_col {
            let (cond, a) = filter_sql(c, op, value, d)?;
            from.push_str(&format!(" WHERE {cond}"));
            args = a;
        }
        let mut order: Vec<String> = Vec::new();
        if let Some(c) = &sort {
            order.push(format!("{} {}", quote(&c.name), if q.get("dir") == Some("desc") { "DESC" } else { "ASC" }));
        }
        order.extend(t.pk().iter().filter(|c| sort.as_ref().is_none_or(|s| s.name != c.name)).map(|c| quote(&c.name)));
        let order = if order.is_empty() { String::new() } else { format!(" ORDER BY {}", order.join(", ")) };
        let sql = format!("SELECT {} FROM {from}{order} LIMIT {} OFFSET {}", select_list(&t, d), PAGE + 1, (page - 1) * PAGE);
        let found = conn.query(&sql, &args)?;
        let total = count(conn, &from, &args)?;
        Ok((t, sort, filter_col, found, total, page))
    });
    let (t, sort, filter_col, found, total, page) = match read {
        Ok(v) => v,
        Err(f) => return fail(cx, &f),
    };
    let desc = q.get("dir") == Some("desc");
    let view = View { t: &t, sort: sort.as_ref(), filter: filter_col.as_ref().map(|c| (c, q.get("op").unwrap_or(""), q.raw("q").unwrap_or(""))) };
    let system = is_system(&t.name);
    let editable = !system && !t.pk().is_empty();

    let mut h = format!("<h1>{}</h1><p class=\"sub\"><a href=\"/_kumi/data\">Data</a> › {} columns", e(&t.name), t.cols.len());
    if system {
        h.push_str(" · a runtime table, read-only here");
    } else if !editable {
        h.push_str(" · no primary key, so rows can be added but not changed or deleted here");
    } else {
        h.push_str(" · double-click any cell to edit inline");
    }
    h.push_str(&format!(" · <a href=\"/_kumi/audit?t={}\">changes made here</a></p>", u(&t.name)));
    h.push_str(&ui::done(cx));

    // The filter, and the way to a new row.
    h.push_str(&format!("<form class=\"bar\" method=\"get\" action=\"/_kumi/data/rows\"><input type=\"hidden\" name=\"t\" value=\"{}\">", e(&t.name)));
    if let Some(c) = view.sort {
        h.push_str(&format!("<input type=\"hidden\" name=\"sort\" value=\"{}\">", e(&c.name)));
        if desc {
            h.push_str("<input type=\"hidden\" name=\"dir\" value=\"desc\">");
        }
    }
    h.push_str("<select name=\"col\" aria-label=\"Column\">");
    for c in &t.cols {
        let chosen = if view.filter.is_some_and(|(f, _, _)| f.name == c.name) { " selected" } else { "" };
        h.push_str(&format!("<option{chosen}>{}</option>", e(&c.name)));
    }
    h.push_str("</select><select name=\"op\" aria-label=\"Comparison\">");
    for (code, label) in OPS {
        let chosen = if view.filter.is_some_and(|(_, op, _)| op == *code) { " selected" } else { "" };
        h.push_str(&format!("<option value=\"{code}\"{chosen}>{}</option>", e(label)));
    }
    h.push_str(&format!(
        "</select><input name=\"q\" value=\"{}\" placeholder=\"value\" aria-label=\"Value\"><button>Filter</button>",
        e(view.filter.map_or("", |(_, _, v)| v))
    ));
    if view.filter.is_some() {
        h.push_str(&format!(" <a href=\"/_kumi/data/rows?t={}\">Clear</a>", u(&t.name)));
    }
    if !system {
        h.push_str(&format!(" <a href=\"/_kumi/data/new?t={}\">Add a row</a>", u(&t.name)));
    }
    h.push_str("</form>");

    if found.is_empty() {
        h.push_str(&ui::empty(match (view.filter.is_some(), page > 1) {
            (_, true) => "No rows this far down.",
            (true, _) => "No rows match the filter.",
            _ => "This table is empty.",
        }));
        return ui::page(cx, "data", &t.name, &h);
    }
    if editable {
        h.push_str("<p id=\"ed-err\" class=\"msg bad\" hidden></p>");
        h.push_str(&format!("<div class=\"scroll\"><table data-t=\"{}\" data-csrf=\"{}\"><tr>", e(&t.name), e(&cx.token())));
        h.push_str("<th></th>");
    } else {
        h.push_str("<div class=\"scroll\"><table><tr>");
    }
    for c in &t.cols {
        // A click sorts by the column; a second click turns the order round.
        let (mine, next_desc) = match view.sort {
            Some(s) if s.name == c.name => (true, !desc),
            _ => (false, false),
        };
        let arrow = if !mine {
            ""
        } else if desc {
            " ↓"
        } else {
            " ↑"
        };
        h.push_str(&format!(
            "<th{}><a href=\"{}\">{}{arrow}</a><small>{}{}</small></th>",
            if c.kind == Kind::Int { " class=\"n\"" } else { "" },
            e(&view.url(Some((c, next_desc)), 1)),
            e(&c.name),
            e(&c.ty.to_ascii_lowercase()),
            if c.pk { " · key" } else { "" }
        ));
    }
    h.push_str("</tr>");
    for row in found.iter().take(PAGE) {
        if editable {
            let kq = key_query(&t, &key_from_row(&t, row));
            let kdata = kq.strip_prefix('&').unwrap_or(&kq);
            h.push_str(&format!("<tr data-k=\"{}\"><td><a href=\"/_kumi/data/row?t={}{}\">Edit</a></td>", e(kdata), u(&t.name), e(&kq)));
        } else {
            h.push_str("<tr>");
        }
        for (c, v) in t.cols.iter().zip(row) {
            let cell_edit = editable && !c.pk && !c.generated;
            match plain(v, c) {
                None => {
                    if cell_edit {
                        h.push_str(&format!(
                            "<td class=\"dim ed\" data-col=\"{}\" data-raw=\"\" data-null=\"1\" title=\"Double-click to edit\">NULL</td>",
                            e(&c.name)
                        ));
                    } else {
                        h.push_str("<td class=\"dim\">NULL</td>");
                    }
                }
                Some(s) if matches!(v, Val::Int(_)) && c.kind != Kind::Bool => {
                    // A column of Unix milliseconds says what time it means on hover.
                    let n = int_of(v);
                    let stamp = (c.name.ends_with("_ms") && (100_000_000_000..10_000_000_000_000).contains(&n)).then(|| format!("{} UTC", ui::stamp(n)));
                    if cell_edit {
                        let title = match stamp {
                            Some(st) => format!("{st} · Double-click to edit"),
                            None => "Double-click to edit".to_string(),
                        };
                        h.push_str(&format!("<td class=\"n ed\" data-col=\"{}\" data-raw=\"{}\" title=\"{}\">{}</td>", e(&c.name), e(&s), e(&title), e(&s)));
                    } else {
                        let title = stamp.map(|st| format!(" title=\"{}\"", e(&st))).unwrap_or_default();
                        h.push_str(&format!("<td class=\"n\"{title}>{}</td>", e(&s)));
                    }
                }
                Some(s) => {
                    if cell_edit {
                        h.push_str(&format!(
                            "<td class=\"ed\" data-col=\"{}\" data-raw=\"{}\" title=\"Double-click to edit\">{}</td>",
                            e(&c.name),
                            e(&s),
                            e(&ui::clip(&s, 120))
                        ));
                    } else {
                        h.push_str(&format!("<td>{}</td>", e(&ui::clip(&s, 120))));
                    }
                }
            }
        }
        h.push_str("</tr>");
    }
    h.push_str("</table></div><p class=\"pager\">");
    let first = (page - 1) * PAGE + 1;
    h.push_str(&format!(
        "<span>Rows {}–{} of {}</span>",
        ui::num(first as i64),
        ui::num((first + found.len().min(PAGE) - 1) as i64),
        count_text(total.max((first + found.len() - 1) as i64))
    ));
    let sorted = view.sort.map(|c| (c, desc));
    if page > 1 {
        h.push_str(&format!("<a href=\"{}\">‹ Previous</a>", e(&view.url(sorted, page - 1))));
    }
    if found.len() > PAGE {
        h.push_str(&format!("<a href=\"{}\">Next ›</a>", e(&view.url(sorted, page + 1))));
    }
    h.push_str("</p>");
    ui::page_with(cx, 200, "data", &t.name, editable, &h)
}

// ---------------------------------------------------------------- the row form

/// What a form shows for one column: the text in the box, and whether "NULL when empty" is ticked.
type Shown = (String, bool);

/// The fields of a row form.
fn fields(t: &Table, shown: &dyn Fn(&Col) -> Shown, inserting: bool) -> String {
    let mut h = String::from("<div class=\"f\">");
    for (i, c) in t.cols.iter().enumerate() {
        let (value, null) = shown(c);
        let mut facts = vec![e(&c.ty.to_ascii_lowercase())];
        if c.pk {
            facts.push("primary key".into());
        } else if c.notnull {
            facts.push("not null".into());
        }
        if let Some(dflt) = &c.default {
            facts.push(format!("default {}", e(&ui::clip(dflt, 40))));
        }
        h.push_str(&format!("<label for=\"c{i}\"><b>{}</b><small>{}</small></label><div>", e(&c.name), facts.join(" · ")));
        if c.generated {
            h.push_str(&format!("<input type=\"text\" id=\"c{i}\" value=\"{}\" disabled> <small>Computed by the database.</small>", e(&value)));
        } else {
            let placeholder = match (inserting && (c.default.is_some() || c.auto), c.notnull, c.kind) {
                (true, _, _) => "leave empty for the default",
                (_, false, Kind::Int | Kind::Bool | Kind::Other) => "empty means NULL",
                (_, _, Kind::Bool) => "true or false",
                _ => "",
            };
            let name = e(&format!("v.{}", c.name));
            if c.kind == Kind::Text {
                // The line break after the tag is dropped by the browser, so one that starts the value survives.
                let lines = value.lines().count().clamp(1, 12);
                h.push_str(&format!("<textarea id=\"c{i}\" name=\"{name}\" rows=\"{lines}\" placeholder=\"{placeholder}\">\n{}</textarea>", e(&value)));
                if !c.notnull {
                    let ticked = if null { " checked" } else { "" };
                    h.push_str(&format!(
                        "<label><input type=\"checkbox\" name=\"{}\"{ticked}> <small>NULL when empty</small></label>",
                        e(&format!("n.{}", c.name))
                    ));
                }
            } else {
                let mode = if c.kind == Kind::Int { " inputmode=\"numeric\"" } else { "" };
                h.push_str(&format!(
                    "<input type=\"text\" id=\"c{i}\" name=\"{name}\" value=\"{}\" placeholder=\"{placeholder}\"{mode} autocomplete=\"off\">",
                    e(&value)
                ));
            }
        }
        h.push_str("</div>");
    }
    h.push_str("</div>");
    h
}

fn key_fields(t: &Table, key: &[Val]) -> String {
    let mut h = format!("<input type=\"hidden\" name=\"t\" value=\"{}\">", e(&t.name));
    for (c, v) in t.pk().iter().zip(key) {
        h.push_str(&format!("<input type=\"hidden\" name=\"{}\" value=\"{}\">", e(&format!("k.{}", c.name)), e(&plain(v, c).unwrap_or_default())));
    }
    h
}

fn key_label(t: &Table, key: &[Val]) -> String {
    t.pk().iter().zip(key).map(|(c, v)| format!("{} {}", c.name, ui::clip(&plain(v, c).unwrap_or_default(), 40))).collect::<Vec<_>>().join(", ")
}

/// The page that changes or deletes one row.
fn edit_page(cx: &Cx, status: u16, t: &Table, key: &[Val], shown: &dyn Fn(&Col) -> Shown, error: Option<&str>) -> Resp {
    let title = format!("{} › {}", t.name, key_label(t, key));
    let mut h = format!(
        "<h1>{}</h1><p class=\"sub\"><a href=\"/_kumi/data\">Data</a> › <a href=\"/_kumi/data/rows?t={}\">{}</a> › {}</p>",
        e(&title),
        u(&t.name),
        e(&t.name),
        e(&key_label(t, key))
    );
    h.push_str(&ui::done(cx));
    if let Some(err) = error {
        h.push_str(&format!("<p class=\"msg bad\">{}</p>", e(err)));
    }
    h.push_str(&format!("<form method=\"post\" action=\"/_kumi/data/update\">{}{}", ui::csrf(cx), key_fields(t, key)));
    h.push_str(&fields(t, shown, false));
    h.push_str("<button class=\"go\">Save</button></form>");
    h.push_str(&format!(
        "<details><summary>Delete this row</summary><form method=\"post\" action=\"/_kumi/data/delete\">{}{}<p>The row is removed at once. The audit trail keeps what it held.</p><button class=\"del\">Delete the row</button></form></details>",
        ui::csrf(cx),
        key_fields(t, key)
    ));
    ui::page_with(cx, status, "data", &title, false, &h)
}

fn new_page(cx: &Cx, status: u16, t: &Table, shown: &dyn Fn(&Col) -> Shown, error: Option<&str>) -> Resp {
    let title = format!("{} › new row", t.name);
    let mut h = format!(
        "<h1>{}</h1><p class=\"sub\"><a href=\"/_kumi/data\">Data</a> › <a href=\"/_kumi/data/rows?t={}\">{}</a> › new row</p>",
        e(&title),
        u(&t.name),
        e(&t.name)
    );
    if let Some(err) = error {
        h.push_str(&format!("<p class=\"msg bad\">Not added. {}</p>", e(err)));
    }
    h.push_str(&format!("<form method=\"post\" action=\"/_kumi/data/insert\">{}<input type=\"hidden\" name=\"t\" value=\"{}\">", ui::csrf(cx), e(&t.name)));
    h.push_str(&fields(t, shown, true));
    h.push_str("<button class=\"go\">Add the row</button></form>");
    ui::page_with(cx, status, "data", &title, false, &h)
}

/// What the person typed, to show the form again after a refusal.
fn typed<'a>(form: &'a Fields) -> impl Fn(&Col) -> Shown + 'a {
    |c: &Col| (form.raw(&format!("v.{}", c.name)).unwrap_or("").to_string(), form.raw(&format!("n.{}", c.name)).is_some())
}

pub fn row(cx: &Cx) -> Resp {
    let d = cx.s.backend.dialect();
    let read = cx.read(|conn| {
        let t = table_of(conn, d, cx.query.get("t"))?;
        writable(&t)?;
        let key = key_of(&t, &cx.query, d)?;
        let row = fetch(conn, &t, d, &key)?.ok_or_else(|| Fail::Missing(format!("{} has no row with {}.", t.name, key_label(&t, &key))))?;
        Ok((t, key, row))
    });
    match read {
        Ok((t, key, row)) => {
            let shown = |c: &Col| {
                let v = t.cols.iter().position(|x| x.name == c.name).and_then(|i| plain(&row[i], c));
                (v.clone().unwrap_or_default(), v.is_none())
            };
            edit_page(cx, 200, &t, &key, &shown, None)
        }
        Err(f) => fail(cx, &f),
    }
}

pub fn new_row(cx: &Cx) -> Resp {
    let d = cx.s.backend.dialect();
    let read = cx.read(|conn| {
        let t = table_of(conn, d, cx.query.get("t"))?;
        writable(&t)?;
        Ok(t)
    });
    match read {
        Ok(t) => new_page(cx, 200, &t, &|c: &Col| (String::new(), !c.notnull), None),
        Err(f) => fail(cx, &f),
    }
}

// ---------------------------------------------------------------- changes

/// After a refused change: the form again with what was typed, or a plain message when the
/// table itself is the problem.
fn refused(cx: &Cx, form: &Fields, f: &Fail, inserting: bool) -> Resp {
    let d = cx.s.backend.dialect();
    let again = cx.read(|conn| {
        let t = table_of(conn, d, form.get("t"))?;
        writable(&t)?;
        let key = if inserting { Vec::new() } else { key_of(&t, form, d)? };
        Ok((t, key))
    });
    match (again, f) {
        (Ok((t, _)), Fail::Refused(_) | Fail::Db(_)) if inserting => new_page(cx, f.status(), &t, &typed(form), Some(f.text())),
        (Ok((t, key)), Fail::Refused(_) | Fail::Db(_)) => edit_page(cx, f.status(), &t, &key, &typed(form), Some(&format!("Not saved. {}", f.text()))),
        _ => fail(cx, f),
    }
}

pub fn insert(cx: &Cx, form: &Fields) -> Resp {
    let d = cx.s.backend.dialect();
    let done = cx.write(|conn| {
        let t = table_of(conn, d, form.get("t"))?;
        writable(&t)?;
        let (mut given, mut args): (Vec<&Col>, Vec<Val>) = (Vec::new(), Vec::new());
        for c in t.cols.iter().filter(|c| !c.generated) {
            let raw = form.raw(&format!("v.{}", c.name)).unwrap_or("");
            if let Some(v) = field_val(c, raw, form.raw(&format!("n.{}", c.name)).is_some(), true, d)? {
                given.push(c);
                args.push(v);
            }
        }
        let pk = t.pk();
        let mut sql = format!("INSERT INTO {}", quote(&t.name));
        if given.is_empty() {
            sql.push_str(" DEFAULT VALUES");
        } else {
            let names = given.iter().map(|c| quote(&c.name)).collect::<Vec<_>>().join(", ");
            let marks = (1..=given.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ");
            sql.push_str(&format!(" ({names}) VALUES ({marks})"));
        }
        // Without a key the row cannot be read back: the audit trail gets what was sent.
        let (key, after) = if pk.is_empty() {
            conn.exec(&sql, &args)?;
            (Vec::new(), object_json(given.iter().copied().zip(&args)))
        } else {
            sql.push_str(&format!(" RETURNING {}", pk.iter().map(|c| quote(&c.name)).collect::<Vec<_>>().join(", ")));
            let key = conn.query(&sql, &args)?.into_iter().next().ok_or_else(|| Fail::Refused("the database stored no row.".into()))?;
            let row = fetch(conn, &t, d, &key)?.ok_or_else(|| Fail::Refused("the new row could not be read back, so nothing was added.".into()))?;
            (key, row_json(&t, &row))
        };
        record(conn, cx, "insert", &t.name, &key_json(&t, &key), None, Some(&after))?;
        Ok(if pk.is_empty() {
            format!("/_kumi/data/rows?t={}&done=inserted", u(&t.name))
        } else {
            format!("/_kumi/data/row?t={}{}&done=inserted", u(&t.name), key_query(&t, &key))
        })
    });
    match done {
        Ok(to) => Resp::redirect(&to),
        Err(f) => refused(cx, form, &f, true),
    }
}

pub fn update(cx: &Cx, form: &Fields) -> Resp {
    let d = cx.s.backend.dialect();
    let done = cx.write(|conn| {
        let t = table_of(conn, d, form.get("t"))?;
        writable(&t)?;
        let key = key_of(&t, form, d)?;
        let before = fetch(conn, &t, d, &key)?.ok_or_else(|| Fail::Missing(format!("{} has no row with {} any more.", t.name, key_label(&t, &key))))?;
        let (mut sets, mut args, mut new_row) = (Vec::new(), Vec::new(), before.clone());
        for (i, c) in t.cols.iter().enumerate().filter(|(_, c)| !c.generated) {
            // A column the form did not carry is left alone.
            let Some(raw) = form.raw(&format!("v.{}", c.name)) else { continue };
            // Text the form was given and sends back untouched is no change, whatever its type.
            let shown = plain(&before[i], c);
            if !raw.is_empty() && (shown.as_deref() == Some(raw) || shown.as_deref() == Some(raw.replace("\r\n", "\n").as_str())) {
                continue;
            }
            let Some(new) = field_val(c, raw, form.raw(&format!("n.{}", c.name)).is_some(), false, d)? else { continue };
            if new != before[i] {
                args.push(new.clone());
                sets.push(format!("{} = ?{}", quote(&c.name), args.len()));
                new_row[i] = new;
            }
        }
        if sets.is_empty() {
            return Ok(format!("/_kumi/data/row?t={}{}&done=unchanged", u(&t.name), key_query(&t, &key)));
        }
        let sql = format!("UPDATE {} SET {} WHERE {}", quote(&t.name), sets.join(", "), where_key(&t, args.len() + 1));
        args.extend(key.iter().cloned());
        let changed = conn.exec(&sql, &args)?;
        if changed != 1 {
            return Err(Fail::Refused(format!("the change would have touched {changed} rows instead of one, so nothing was changed.")));
        }
        // The key itself may be what changed.
        let new_key = key_from_row(&t, &new_row);
        let after = fetch(conn, &t, d, &new_key)?.ok_or_else(|| Fail::Refused("the row could not be read back, so nothing was changed.".into()))?;
        record(conn, cx, "update", &t.name, &key_json(&t, &key), Some(&row_json(&t, &before)), Some(&row_json(&t, &after)))?;
        Ok(format!("/_kumi/data/row?t={}{}&done=updated", u(&t.name), key_query(&t, &key_from_row(&t, &after))))
    });
    match done {
        Ok(to) => Resp::redirect(&to),
        Err(f) => refused(cx, form, &f, false),
    }
}

/// Update one cell inline from the table view. Writes the audit trail and wakes live pages
/// watching the table in the same transaction, answering with JSON so the table updates in place.
pub fn cell(cx: &Cx, form: &Fields) -> Resp {
    let d = cx.s.backend.dialect();
    let done = cx.write(|conn| {
        let t = table_of(conn, d, form.get("t"))?;
        writable(&t)?;
        let col_name = form.get("col").ok_or_else(|| Fail::Refused("no column was named.".into()))?;
        let (idx, c) =
            t.cols.iter().enumerate().find(|(_, c)| c.name == col_name).ok_or_else(|| Fail::Missing(format!("{} has no column called {col_name}.", t.name)))?;
        if c.generated {
            return Err(Fail::Refused(format!("{} is computed by the database and cannot be changed.", c.name)));
        }
        if c.pk {
            return Err(Fail::Refused("primary key columns are changed from the Edit row form, not inline.".into()));
        }
        let key = key_of(&t, form, d)?;
        let before = fetch(conn, &t, d, &key)?.ok_or_else(|| Fail::Missing(format!("{} has no row with {} any more.", t.name, key_label(&t, &key))))?;
        let raw = form.raw("v").unwrap_or("");
        let shown = plain(&before[idx], c);
        if !raw.is_empty() && (shown.as_deref() == Some(raw) || shown.as_deref() == Some(raw.replace("\r\n", "\n").as_str())) {
            let s = shown.unwrap_or_default();
            return Ok((s.clone(), ui::clip(&s, 120), false, true));
        }
        let Some(new) = field_val(c, raw, form.raw("n").is_some(), false, d)? else {
            let (s, is_null) = match shown {
                Some(s) => (s, false),
                None => (String::new(), true),
            };
            return Ok((s.clone(), ui::clip(&s, 120), is_null, true));
        };
        if new == before[idx] {
            let (s, is_null) = match shown {
                Some(s) => (s, false),
                None => (String::new(), true),
            };
            return Ok((s.clone(), ui::clip(&s, 120), is_null, true));
        }
        let mut args = vec![new];
        let sql = format!("UPDATE {} SET {} = ?1 WHERE {}", quote(&t.name), quote(&c.name), where_key(&t, 2));
        args.extend(key.iter().cloned());
        let changed = conn.exec(&sql, &args)?;
        if changed != 1 {
            return Err(Fail::Refused(format!("the change would have touched {changed} rows instead of one, so nothing was changed.")));
        }
        let after = fetch(conn, &t, d, &key)?.ok_or_else(|| Fail::Refused("the row could not be read back, so nothing was changed.".into()))?;
        record(conn, cx, "update", &t.name, &key_json(&t, &key), Some(&row_json(&t, &before)), Some(&row_json(&t, &after)))?;
        let (s, is_null) = match plain(&after[idx], c) {
            Some(s) => (s, false),
            None => (String::new(), true),
        };
        Ok((s.clone(), ui::clip(&s, 120), is_null, false))
    });
    match done {
        Ok((raw, display, is_null, unchanged)) => {
            let mut body = String::from("{\"ok\":true,\"raw\":");
            json::str_into(&mut body, &raw);
            body.push_str(",\"display\":");
            json::str_into(&mut body, &display);
            body.push_str(&format!(",\"null\":{is_null},\"unchanged\":{unchanged}}}"));
            let mut resp = Resp::json(200, body);
            resp.headers.push(("cache-control".into(), "no-store".into()));
            resp
        }
        Err(f) => {
            let mut body = String::from("{\"ok\":false,\"error\":");
            json::str_into(&mut body, f.text());
            body.push('}');
            let mut resp = Resp::json(f.status(), body);
            resp.headers.push(("cache-control".into(), "no-store".into()));
            resp
        }
    }
}

pub fn delete(cx: &Cx, form: &Fields) -> Resp {
    let d = cx.s.backend.dialect();
    let done = cx.write(|conn| {
        let t = table_of(conn, d, form.get("t"))?;
        writable(&t)?;
        let key = key_of(&t, form, d)?;
        let before = fetch(conn, &t, d, &key)?.ok_or_else(|| Fail::Missing(format!("{} has no row with {} any more.", t.name, key_label(&t, &key))))?;
        let gone = conn.exec(&format!("DELETE FROM {} WHERE {}", quote(&t.name), where_key(&t, 1)), &key)?;
        if gone != 1 {
            return Err(Fail::Refused(format!("the delete would have removed {gone} rows instead of one, so nothing was deleted.")));
        }
        record(conn, cx, "delete", &t.name, &key_json(&t, &key), Some(&row_json(&t, &before)), None)?;
        Ok(format!("/_kumi/data/rows?t={}&done=deleted", u(&t.name)))
    });
    match done {
        Ok(to) => Resp::redirect(&to),
        // The row is shown again with the reason: most often another table still points at it.
        Err(f @ Fail::Db(_)) => {
            let again = cx.read(|conn| {
                let t = table_of(conn, d, form.get("t"))?;
                let key = key_of(&t, form, d)?;
                let row = fetch(conn, &t, d, &key)?.ok_or_else(|| Fail::Missing(String::new()))?;
                Ok((t, key, row))
            });
            match again {
                Ok((t, key, row)) => {
                    let shown = |c: &Col| {
                        let v = t.cols.iter().position(|x| x.name == c.name).and_then(|i| plain(&row[i], c));
                        (v.clone().unwrap_or_default(), v.is_none())
                    };
                    edit_page(cx, f.status(), &t, &key, &shown, Some(&format!("Not deleted. {}", f.text())))
                }
                Err(_) => fail(cx, &f),
            }
        }
        Err(f) => fail(cx, &f),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sqlite::Sqlite;

    fn db() -> Sqlite {
        let mut c = Sqlite::memory();
        c.batch(
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL DEFAULT '', tag TEXT, score REAL, blob_col BLOB, \
             upper_body TEXT GENERATED ALWAYS AS (upper(body)) VIRTUAL);
             CREATE TABLE pairs (a TEXT NOT NULL, b INTEGER NOT NULL, note TEXT, PRIMARY KEY (a, b));
             CREATE TABLE \"odd \"\"name\" (\"select\" TEXT, \"a b\" INTEGER);
             CREATE TABLE kumi_jobs (id INTEGER PRIMARY KEY);",
        )
        .unwrap();
        c
    }

    #[test]
    fn the_catalog_is_read_as_the_database_states_it() {
        let mut c = db();
        let names: Vec<String> = table_names(&mut c, Dialect::Sqlite).unwrap().into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["kumi_jobs", "notes", "odd \"name", "pairs"]);
        let t = describe(&mut c, Dialect::Sqlite, "notes").unwrap().unwrap();
        let facts: Vec<(&str, Kind, bool, bool, bool, bool)> = t.cols.iter().map(|c| (c.name.as_str(), c.kind, c.notnull, c.pk, c.auto, c.generated)).collect();
        assert_eq!(
            facts,
            [
                ("id", Kind::Int, true, true, true, false),
                ("owner_id", Kind::Int, true, false, false, false),
                ("body", Kind::Text, true, false, false, false),
                ("tag", Kind::Text, false, false, false, false),
                ("score", Kind::Other, false, false, false, false),
                ("blob_col", Kind::Other, false, false, false, false),
                ("upper_body", Kind::Text, false, false, false, true),
            ]
        );
        assert_eq!(t.cols[2].default.as_deref(), Some("''"));
        let pairs = describe(&mut c, Dialect::Sqlite, "pairs").unwrap().unwrap();
        assert_eq!(pairs.pk().iter().map(|c| (c.name.as_str(), c.auto)).collect::<Vec<_>>(), [("a", false), ("b", false)]);
        // Only an exact name from the catalog is a table.
        for no in ["Notes", "notes ", "notes; DROP TABLE notes", "sqlite_master", "main.notes", ""] {
            assert!(describe(&mut c, Dialect::Sqlite, no).unwrap().is_none(), "{no}");
        }
        assert!(is_system("kumi_jobs") && !is_system("notes"));
    }

    #[test]
    fn odd_names_are_quoted_and_blobs_are_read_as_a_note() {
        let mut c = db();
        let d = Dialect::Sqlite;
        let t = describe(&mut c, d, "odd \"name").unwrap().unwrap();
        c.exec(&format!("INSERT INTO {} ({}, {}) VALUES (?1, ?2)", quote(&t.name), quote("select"), quote("a b")), &[Val::from("x"), Val::Int(2)]).unwrap();
        let rows = c.query(&format!("SELECT {} FROM {}", select_list(&t, d), quote(&t.name)), &[]).unwrap();
        assert_eq!(rows, vec![vec![Val::from("x"), Val::Int(2)]]);
        assert_eq!(quote("a\"b"), "\"a\"\"b\"");
        c.batch("INSERT INTO notes (id, owner_id, blob_col, score) VALUES (1, 7, x'0102ff', 1.5)").unwrap();
        let notes = describe(&mut c, d, "notes").unwrap().unwrap();
        let row = fetch(&mut c, &notes, d, &[Val::Int(1)]).unwrap().unwrap();
        assert_eq!(row[5], Val::from("[blob, 3 bytes]"));
        assert_eq!(row[4], Val::Float(1.5));
        assert_eq!(row_json(&notes, &row), r#"{"id":1,"owner_id":7,"body":"","tag":null,"score":1.5,"blob_col":"[blob, 3 bytes]","upper_body":""}"#);
        assert_eq!(key_json(&notes, &[Val::Int(1)]), r#"{"id":1}"#);
    }

    #[test]
    fn form_text_becomes_values_by_the_column_s_type() {
        let mut c = db();
        let d = Dialect::Sqlite;
        let t = describe(&mut c, d, "notes").unwrap().unwrap();
        let col = |n: &str| t.col(n).unwrap();
        let val = |n: &str, raw: &str, null: bool, inserting: bool| field_val(col(n), raw, null, inserting, d).map_err(|f| f.text().to_string());
        assert_eq!(val("owner_id", " 42 ", false, true), Ok(Some(Val::Int(42))));
        assert!(val("owner_id", "4x", false, true).unwrap_err().contains("not a whole number"));
        assert!(val("owner_id", "", false, true).unwrap_err().contains("needs a value"));
        // The id is left to the database when adding; so is a column with a default.
        assert_eq!(val("id", "", false, true), Ok(None));
        assert_eq!(val("body", "", false, true), Ok(None));
        assert_eq!(val("body", "", false, false), Ok(Some(Val::from(""))));
        // An empty text box is NULL only when the box says so; other kinds have no empty value.
        assert_eq!(val("tag", "", true, true), Ok(Some(Val::Null)));
        assert_eq!(val("tag", "", false, true), Ok(Some(Val::from(""))));
        assert_eq!(val("score", "", false, false), Ok(Some(Val::Null)));
        assert_eq!(val("tag", "a\r\nb", false, false), Ok(Some(Val::from("a\nb"))));
        // PostgreSQL judges what is not a number itself.
        assert_eq!(to_val(col("owner_id"), "4x", Dialect::Postgres).ok(), Some(Val::from("4x")));
        let flag = Col { name: "ok".into(), ty: "boolean".into(), notnull: true, default: None, pk: false, auto: false, generated: false, kind: Kind::Bool };
        assert_eq!(to_val(&flag, "true", Dialect::Postgres).ok(), Some(Val::Int(1)));
        assert_eq!(to_val(&flag, "f", Dialect::Postgres).ok(), Some(Val::Int(0)));
        assert_eq!(plain(&Val::Int(1), &flag), Some("true".into()));
    }

    #[test]
    fn filters_bind_their_value() {
        let mut c = db();
        let d = Dialect::Sqlite;
        c.batch("INSERT INTO notes (id, owner_id, body, tag) VALUES (1, 7, '100% sure', 'a'), (2, 7, 'under_score', NULL), (3, 8, 'Plain', 'b')").unwrap();
        let t = describe(&mut c, d, "notes").unwrap().unwrap();
        let mut ids = |col: &str, op: &str, q: &str| {
            let (cond, args) = filter_sql(t.col(col).unwrap(), op, q, d).unwrap_or_else(|f| panic!("{}", f.text()));
            c.query(&format!("SELECT id FROM notes WHERE {cond} ORDER BY id"), &args).unwrap().iter().map(|r| int_of(&r[0])).collect::<Vec<_>>()
        };
        assert_eq!(ids("owner_id", "eq", "7"), [1, 2]);
        assert_eq!(ids("owner_id", "gt", "7"), [3]);
        assert_eq!(ids("body", "contains", "PLAIN"), [3]);
        // The wildcards of LIKE are taken literally.
        assert_eq!(ids("body", "contains", "%"), [1]);
        assert_eq!(ids("body", "contains", "_"), [2]);
        assert_eq!(ids("body", "starts", "under"), [2]);
        assert_eq!(ids("tag", "null", ""), [2]);
        assert_eq!(ids("tag", "notnull", "ignored"), [1, 3]);
        assert_eq!(ids("tag", "ne", "a"), [3]);
        // A value is never part of the statement.
        assert_eq!(ids("body", "eq", "x' OR '1'='1"), [] as [i64; 0]);
        assert!(filter_sql(t.col("body").unwrap(), "regex", "x", d).is_err());
        assert!(filter_sql(t.col("owner_id").unwrap(), "eq", "seven", d).is_err());
    }

    #[test]
    fn a_change_is_summarised_by_what_differs() {
        let s = change_summary(Some(r#"{"id":1,"name":"Ada","note":null}"#), Some(r#"{"id":1,"name":"<b>Ada</b>","note":"x"}"#));
        assert_eq!(s, "<b>name</b>: &quot;Ada&quot; → &quot;&lt;b&gt;Ada&lt;/b&gt;&quot;<br><b>note</b>: null → &quot;x&quot;");
        assert_eq!(change_summary(None, Some(r#"{"id":2}"#)), "{&quot;id&quot;:2}");
        assert_eq!(change_summary(None, None), "");
    }
}
