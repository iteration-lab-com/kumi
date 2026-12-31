//! Bringing a database to the state the binary expects, at start.
//!
//! A new database is created from `schema.sql`, and every migration the binary carries is
//! recorded as applied. An existing database gets the migrations it has not seen, in number
//! then filename order, each in its own transaction. `kumi check` has already proved that all migrations
//! together give `schema.sql`, so after this the database matches what every query was
//! checked against.
//!
//! Everything here goes through `Conn`, with what differs between the databases (the two
//! SQLite pragmas a table rebuild needs, PostgreSQL's sequences and its lock for start-up)
//! behind a dialect test.
//!
//! **Several processes may start at the same moment against one database.** On PostgreSQL
//! the whole of this file runs under one advisory lock per schema, so a second process waits
//! until the first is done and then finds nothing left to do. On SQLite every step that
//! writes takes the database's write lock first (`BEGIN IMMEDIATE`) and looks again, under
//! the lock, at what another process may have done meanwhile; a process that cannot get the
//! lock within five seconds refuses to start.
//!
//! **A start that fails leaves nothing behind**: a new database is created in one
//! transaction, the runtime's own tables included, and each migration is one transaction.
use crate::db::{Backend, Conn, DbError, Dialect, Val};
use crate::server::{App, Config};
use std::collections::BTreeMap;

/// One row per migration this database has: applied by a start (`run`), part of the schema
/// the database was created from (`created`), or taken as already there when a database
/// older than the app's migrations was adopted (`baseline`).
const HISTORY: &str =
    "CREATE TABLE IF NOT EXISTS kumi_migrations (name TEXT PRIMARY KEY, checksum TEXT NOT NULL, applied_ms BIGINT NOT NULL, how TEXT NOT NULL)";

fn sha(text: &str) -> String {
    crate::sha::hex(&crate::sha::sha256(text.as_bytes()))
}

/// The checksum recorded for a migration. Line endings do not count, so a checkout that
/// rewrites them does not look like an edit.
pub fn checksum(sql: &str) -> String {
    sha(&sql.replace("\r\n", "\n"))
}

/// The schema checksums a migration names as its baseline: lines `-- kumi:baseline <sha256>`
/// in the comment block at the top of the file. A database created from a `schema.sql` with
/// that checksum already has everything up to and including the migration.
pub fn baselines(sql: &str) -> Vec<&str> {
    sql.lines()
        .map(str::trim)
        .take_while(|l| l.is_empty() || l.starts_with("--"))
        .filter_map(|l| l.strip_prefix("-- kumi:baseline "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect()
}

/// What a start has to do to an existing database. Indexes point into the app's migrations.
#[derive(Debug, PartialEq, Default)]
pub struct Plan {
    /// Recorded as applied without running: the database already has them.
    pub adopt: Vec<usize>,
    /// Run, in this order.
    pub pending: Vec<usize>,
    /// Something the operator should know, printed once.
    pub note: Option<String>,
}

/// Decide what to do, without touching the database. `created_from` is the checksum of the
/// `schema.sql` the database was created from (or last brought to), `want` the checksum of
/// the binary's `schema.sql`, `applied` the recorded `(name, checksum)` pairs, and `baseline`
/// the operator's `KUMI_BASELINE`.
#[cold]
#[inline(never)]
pub fn plan(
    db: &str,
    migrations: &[(&str, &str)],
    created_from: &str,
    want: &str,
    applied: &[(String, String)],
    baseline: Option<&str>,
) -> Result<Plan, String> {
    if migrations.is_empty() {
        if let Some((last, _)) = applied.iter().max() {
            return Err(format!(
                "{db} has a migration history (last applied: {last}), but this build has no migrations. Start the build that made that history, or a newer one."
            ));
        }
        if created_from != want {
            return Err(format!(
                "schema.sql changed since {db} was created, and this app has no migrations to bring the database along. Nothing was changed. Give the app a history: `kumi migrate baseline <the schema.sql this database was created from>`, then `kumi migrate new <name>` for the change, then build and start again. Or point KUMI_DB at a new database."
            ));
        }
        return Ok(Plan::default());
    }
    for (name, sum) in applied {
        match migrations.iter().find(|(n, _)| n == name) {
            None => {
                return Err(format!(
                    "{db} has applied migration {name}, which this build does not contain. Nothing was changed. Start the build that has it, or a newer one."
                ));
            }
            Some((_, sql)) if checksum(sql) != *sum => {
                return Err(format!(
                    "migration {name} was changed after it was applied to {db} (applied {}, this build {}). Nothing was changed. Restore the file as it was applied and put the new change in a new migration.",
                    &sum[..sum.len().min(12)],
                    &checksum(sql)[..12]
                ));
            }
            Some(_) => {}
        }
    }
    let mut p = Plan::default();
    if !applied.is_empty() {
        if baseline.is_some() {
            p.note = Some(format!("KUMI_BASELINE is ignored: {db} already has a migration history. Remove it from the environment."));
        }
    } else if let Some(name) = baseline {
        // The operator states where a database older than the migrations stands.
        let Some(at) = migrations.iter().position(|(n, _)| *n == name) else {
            return Err(format!(
                "KUMI_BASELINE={name} names no migration of this build. The migrations are: {}",
                migrations.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
            ));
        };
        p.adopt = (0..=at).collect();
        p.note = Some(format!("{db} is taken to have everything up to and including {name}, as KUMI_BASELINE says. Remove KUMI_BASELINE now."));
    } else if let Some(at) = migrations.iter().rposition(|(_, sql)| baselines(sql).contains(&created_from)) {
        p.adopt = (0..=at).collect();
    } else if created_from == want {
        // Created from exactly this schema.sql, which all migrations together are proved to give.
        p.adopt = (0..migrations.len()).collect();
    } else {
        return Err(format!(
            "{db} was created before this app had migrations, from a schema.sql (checksum {created_from}) that no migration names as its baseline, so it is not known which migrations it already has. Nothing was changed. If it has none of them beyond the first, the first migration must be that schema.sql: `kumi migrate baseline <that schema.sql>` writes it. If you know the last migration it already has, start once with KUMI_BASELINE=<its file name>."
        ));
    }
    let done = |i: usize| p.adopt.contains(&i) || applied.iter().any(|(n, _)| *n == migrations[i].0);
    p.pending = (0..migrations.len()).filter(|i| !done(*i)).collect();
    Ok(p)
}

fn err(e: DbError) -> String {
    e.0
}

/// The database being set up, as far as the statements differ. With `PG` false it is SQLite,
/// known when the program is built: what is PostgreSQL's alone is then not in the program.
#[derive(Clone, Copy)]
struct On<'a, const PG: bool> {
    dialect: Dialect,
    runtime_schema: Option<&'a str>,
}

impl<'a, const PG: bool> On<'a, PG> {
    fn postgres(self) -> bool {
        PG && self.dialect == Dialect::Postgres
    }

    fn dialect(self) -> Dialect {
        if self.postgres() { Dialect::Postgres } else { Dialect::Sqlite }
    }

    /// `[db] runtime_schema`: a schema for the runtime's own tables, which only PostgreSQL has.
    fn own_schema(self) -> Option<&'a str> {
        if self.postgres() { self.runtime_schema } else { None }
    }
}

/// Recorded unless another process recorded it first. Call inside a transaction.
fn record_in<const PG: bool>(c: &mut dyn Conn, on: On<PG>, name: &str, sql: &str, how: &str) -> Result<(), DbError> {
    let mig = rt_table(on, "kumi_migrations");
    if !c.query(&format!("SELECT 1 FROM {mig} WHERE name = ?1"), &[name.into()])?.is_empty() {
        return Ok(());
    }
    c.exec(
        &format!("INSERT INTO {mig} (name, checksum, applied_ms, how) VALUES (?1, ?2, ?3, ?4)"),
        &[name.into(), checksum(sql).into(), crate::run::now_ms().into(), how.into()],
    )
    .map(|_| ())
}

/// Serialises start-up between processes on PostgreSQL: taken with the schema's name.
const SETUP_LOCK: i64 = 20_261_204;

/// Every table of a named PostgreSQL schema, with its columns.
fn tables_in_pg_schema(c: &mut dyn Conn, schema: &str) -> Result<BTreeMap<String, Vec<String>>, DbError> {
    let sql = "SELECT c.relname::text, a.attname::text FROM pg_class c \
               JOIN pg_namespace n ON n.oid = c.relnamespace \
               JOIN pg_attribute a ON a.attrelid = c.oid \
               WHERE n.nspname = ?1 AND c.relkind IN ('r', 'p') AND a.attnum > 0 AND NOT a.attisdropped \
               ORDER BY c.relname, a.attnum";
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for r in c.query(sql, &[schema.into()])? {
        if let (Some(Val::Text(t)), Some(Val::Text(col))) = (r.first(), r.get(1)) {
            out.entry(t.clone()).or_default().push(col.clone());
        }
    }
    Ok(out)
}

/// Whether this app's runtime features require Kumi's `kumi_*` system tables at startup.
fn needs_runtime_tables(app: &App) -> bool {
    !app.jobs.is_empty()
        || app.watch.iter().any(|(t, _)| *t == crate::run::SESSION_ENDS)
        || std::env::var("KUMI_SESSION_ENDS").is_ok_and(|v| v == "1")
        || crate::calls::enabled()
        || crate::files::keeps_files()
        || std::env::var("KUMI_DASHBOARD").is_ok_and(|v| !v.is_empty() && v != "off")
}

/// Start against a database whose application tables are managed outside Kumi (`[db] migrations = "external"`).
/// Never runs `schema.sql`, never creates or checks `kumi_migrations`, and never alters foreign tables.
#[cold]
#[inline(never)]
fn prepare_external<const PG: bool>(app: &App, db: &str, on: On<PG>, c: &mut dyn Conn, sys_want: &str, off: bool) -> Result<(), String> {
    let have = match on.own_schema() {
        Some(rs) => tables_in_pg_schema(c, rs).map_err(err)?,
        _ => tables(c, on).map_err(err)?,
    };
    let missing = crate::sysschema::missing(&have);
    if off {
        if !missing.is_empty() && needs_runtime_tables(app) {
            let where_at = on.own_schema().map_or_else(String::new, |rs| format!(" in schema `{rs}`"));
            return Err(format!(
                "{db} needs Kumi's runtime tables{where_at} ({}) before this build can serve it. Nothing was changed, because KUMI_MIGRATE=off. Start once without KUMI_MIGRATE=off (or provision the runtime tables first).",
                missing.join(", ")
            ));
        }
        return Ok(());
    }
    // Fast path: system tables already match this runtime build.
    if missing.is_empty()
        && let Ok(rows) = c.query("SELECT value FROM kumi_meta WHERE key = 'sysschema'", &[])
        && rows.first().and_then(|r| r.first()) == Some(&Val::Text(sys_want.to_string()))
    {
        return Ok(());
    }
    match on.own_schema() {
        Some(rs) => {
            let exists = c.query("SELECT 1 FROM pg_namespace WHERE nspname = ?1", &[rs.into()]).map_err(err)?;
            if exists.is_empty() {
                c.batch(&format!("CREATE SCHEMA IF NOT EXISTS {}", crate::postgres::ident(rs))).map_err(err)?;
            }
            c.begin(true).map_err(err)?;
            let r = (|| -> Result<(), DbError> {
                c.batch(&format!("SET LOCAL search_path TO {}", crate::postgres::ident(rs)))?;
                crate::sysschema::install(c, on.dialect())?;
                c.exec(
                    "INSERT INTO kumi_meta (key, value) VALUES ('sysschema', ?1) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    &[sys_want.into()],
                )?;
                c.commit()
            })();
            if let Err(e) = r {
                let _ = c.rollback();
                return Err(e.0);
            }
        }
        _ => {
            if !missing.is_empty() {
                crate::sysschema::install(c, on.dialect()).map_err(err)?;
            }
            let _ = c
                .exec("INSERT INTO kumi_meta (key, value) VALUES ('sysschema', ?1) ON CONFLICT (key) DO UPDATE SET value = excluded.value", &[sys_want.into()]);
        }
    }
    Ok(())
}

/// Extract lower-case table names declared via `CREATE TABLE [IF NOT EXISTS] <name>` in `schema.sql`.
/// Used in multi-service shared-Postgres mode (`[db] runtime_schema`) so a new service only checks
/// whether its own declared tables already exist in `current_schema()`, ignoring sibling services' tables.
fn declared_table_names(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = sql.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Skip SQL line comments `-- ...` and block comments `/* ... */`.
        if bytes[i..].starts_with(b"--") {
            i = lower[i + 2..].find('\n').map_or(bytes.len(), |k| i + 2 + k + 1);
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            i = lower[i + 2..].find("*/").map_or(bytes.len(), |k| i + 2 + k + 2);
            continue;
        }
        if bytes[i..].starts_with(b"create")
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_')
            && bytes.get(i + 6).is_some_and(|b| b.is_ascii_whitespace())
        {
            let rest = lower[i + 6..].trim_start();
            let rest = rest.strip_prefix("unlogged").map_or(rest, |r| if r.starts_with(char::is_whitespace) { r.trim_start() } else { rest });
            if let Some(after_table) = rest.strip_prefix("table").filter(|r| r.starts_with(char::is_whitespace)) {
                let mut r = after_table.trim_start();
                if let Some(a) = r.strip_prefix("if").filter(|x| x.starts_with(char::is_whitespace)) {
                    let a = a.trim_start();
                    if let Some(b) = a.strip_prefix("not").filter(|x| x.starts_with(char::is_whitespace)) {
                        let b = b.trim_start();
                        if let Some(c) = b.strip_prefix("exists").filter(|x| x.starts_with(char::is_whitespace)) {
                            r = c.trim_start();
                        }
                    }
                }
                let tok: String = r.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '"')).collect();
                let name = tok.rsplit('.').next().unwrap_or(&tok).trim_matches('"').to_string();
                if !name.is_empty() && !out.contains(&name) {
                    out.push(name);
                }
            }
        }
        i += 1;
    }
    out
}

/// Qualified table name for a Kumi runtime table (`kumi_meta`, `kumi_migrations`) when `runtime_schema`
/// is configured on PostgreSQL, preventing any accidental collision with another service's schema.
fn rt_table<const PG: bool>(on: On<PG>, name: &str) -> String {
    match on.own_schema() {
        Some(rs) => format!("{}.{name}", crate::postgres::ident(rs)),
        _ => name.to_string(),
    }
}

/// Ensure the PostgreSQL `runtime_schema` exists before installing `kumi_*` tables into it.
fn ensure_pg_runtime_schema(c: &mut dyn Conn, rs: &str) -> Result<(), String> {
    let exists = c.query("SELECT 1 FROM pg_namespace WHERE nspname = ?1", &[rs.into()]).map_err(err)?;
    if exists.is_empty() {
        c.batch(&format!("CREATE SCHEMA IF NOT EXISTS {}", crate::postgres::ident(rs))).map_err(err)?;
    }
    Ok(())
}

/// Install Kumi's runtime tables (and optionally `kumi_migrations`) into `runtime_schema` when set
/// on PostgreSQL, keeping `search_path` restored for the caller's application schema afterwards.
/// Must be called inside an open transaction when `runtime_schema.is_some()`.
fn install_sys_in_tx<const PG: bool>(c: &mut dyn Conn, on: On<PG>, with_history: bool) -> Result<(), DbError> {
    match on.own_schema() {
        Some(rs) => {
            let prev = c
                .query("SELECT current_setting('search_path')", &[])?
                .first()
                .and_then(|r| r.first())
                .and_then(|v| if let Val::Text(s) = v { Some(s.clone()) } else { None })
                .unwrap_or_else(|| format!("public, {}", crate::postgres::ident(rs)));
            c.batch(&format!("SET LOCAL search_path TO {}", crate::postgres::ident(rs)))?;
            crate::sysschema::install(c, on.dialect())?;
            if with_history {
                c.batch(HISTORY)?;
            }
            c.batch(&format!("SET LOCAL search_path TO {prev}"))?;
            Ok(())
        }
        _ => {
            crate::sysschema::install(c, on.dialect())?;
            if with_history {
                c.batch(HISTORY)?;
            }
            Ok(())
        }
    }
}

/// Every table of the schema the connection works in, with its columns.
fn tables<const PG: bool>(c: &mut dyn Conn, on: On<PG>) -> Result<BTreeMap<String, Vec<String>>, DbError> {
    let sql = match on.dialect() {
        Dialect::Sqlite => {
            "SELECT m.name, p.name FROM sqlite_master m JOIN pragma_table_info(m.name) p WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY m.name, p.cid"
        }
        Dialect::Postgres => {
            "SELECT c.relname::text, a.attname::text FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid \
             WHERE c.relnamespace = current_schema()::regnamespace AND c.relkind IN ('r', 'p') AND a.attnum > 0 AND NOT a.attisdropped ORDER BY c.relname, a.attnum"
        }
    };
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for r in c.query(sql, &[])? {
        if let (Some(Val::Text(t)), Some(Val::Text(col))) = (r.first(), r.get(1)) {
            out.entry(t.clone()).or_default().push(col.clone());
        }
    }
    Ok(out)
}

/// The checksum of the `schema.sql` the database was created from; `None` for a database no
/// server of this app has set up.
fn created_from<const PG: bool>(c: &mut dyn Conn, on: On<PG>, sys_have: &BTreeMap<String, Vec<String>>, db: &str) -> Result<Option<String>, String> {
    if !sys_have.contains_key("kumi_meta") {
        return Ok(None);
    }
    let meta = rt_table(on, "kumi_meta");
    match c.query(&format!("SELECT value FROM {meta} WHERE key = 'schema'"), &[]).map_err(err)?.first().and_then(|r| r.first()) {
        None => Ok(None),
        Some(Val::Text(h)) => Ok(Some(h.clone())),
        Some(_) => Err(format!("{db}: kumi_meta holds no schema checksum")),
    }
}

/// A new database, in one transaction: the runtime's tables, the schema as written, every
/// migration recorded as already there, the seed. `Ok(false)` when another process created
/// it while this one waited for the lock.
#[cold]
#[inline(never)]
fn create<const PG: bool>(c: &mut dyn Conn, on: On<PG>, app: &App, want: &str, db: &str) -> Result<bool, String> {
    if let Some(rs) = on.own_schema() {
        ensure_pg_runtime_schema(c, rs)?;
    }
    c.begin(true).map_err(err)?;
    let r = (|| {
        // SQLite: this transaction holds the write lock, so what is read now stays true.
        let sys_have = match on.own_schema() {
            Some(rs) => tables_in_pg_schema(c, rs).map_err(err)?,
            _ => tables(c, on).map_err(err)?,
        };
        if created_from(c, on, &sys_have, db)?.is_some() {
            return Ok(false);
        }
        install_sys_in_tx(c, on, true).map_err(err)?;
        c.batch(app.schema).map_err(|e| format!("schema.sql: {}", e.0))?;
        let meta = rt_table(on, "kumi_meta");
        c.exec(&format!("INSERT INTO {meta} (key, value) VALUES ('schema', ?1)"), &[want.into()]).map_err(err)?;
        let sys_stamp = crate::sysschema::stamp();
        c.exec(&format!("INSERT INTO {meta} (key, value) VALUES ('sysschema', ?1)"), &[sys_stamp.as_str().into()]).map_err(err)?;
        for (name, sql) in app.migrations {
            record_in(c, on, name, sql, "created").map_err(err)?;
        }
        let mut seeded: Option<(String, usize)> = None;
        if let Ok(seed) = std::env::var("KUMI_SEED") {
            let sql = std::fs::read_to_string(&seed).map_err(|e| format!("{seed}: {e}"))?;
            let expanded = crate::time::expand_seed_clock(&sql, crate::run::now_ms());
            let stmts = count_sql_statements(&expanded);
            c.batch(&expanded).map_err(|e| format!("{seed}: {}", e.0))?;
            if on.postgres() {
                // The seed gave its rows ids; the first row the app inserts must get a free one.
                crate::postgres::sync_sequences(c).map_err(|e| format!("{seed}: {}", e.0))?;
            }
            seeded = Some((seed, stmts));
        }
        c.commit().map_err(err)?;
        match seeded {
            Some((seed, stmts)) => {
                crate::log::info(
                    "start",
                    &format!("created {db} from schema.sql, seeded from {seed} ({stmts} statement{})", if stmts == 1 { "" } else { "s" }),
                );
            }
            None => {
                crate::log::info("start", &format!("created {db} from schema.sql"));
            }
        }
        Ok(true)
    })();
    if !matches!(r, Ok(true)) {
        let _ = c.rollback();
    }
    r
}

fn count_sql_statements(sql: &str) -> usize {
    let b = sql.as_bytes();
    let (mut i, mut count, mut has_token) = (0, 0, false);
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' => {
                let q = b[i];
                has_token = true;
                i += 1;
                while i < b.len() {
                    if b[i] == q {
                        if i + 1 < b.len() && b[i + 1] == q {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'-' if i + 1 < b.len() && b[i + 1] == b'-' => {
                i += 2;
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(b.len());
            }
            b';' => {
                if has_token {
                    count += 1;
                    has_token = false;
                }
                i += 1;
            }
            c if c.is_ascii_whitespace() => i += 1,
            _ => {
                has_token = true;
                i += 1;
            }
        }
    }
    if has_token { count + 1 } else { count }
}

/// Why a migration was not applied.
struct Failed {
    msg: String,
    /// The database stopped it every time because it collided with other transactions:
    /// nothing is wrong with the migration.
    collided: bool,
}

/// Run one migration in its own transaction. `Ok(false)` when another process applied it
/// while this one waited.
#[cold]
#[inline(never)]
fn apply_in<const PG: bool>(c: &mut dyn Conn, on: On<PG>, name: &str, sql: &str) -> Result<bool, Failed> {
    let plain = |msg: String| Failed { msg, collided: false };
    // SQLite changes most things about a table by building a new one and swapping it in,
    // which only works with foreign keys unenforced. The switch has no effect inside a
    // transaction, so it is thrown here, and the references are checked before commit instead.
    if !on.postgres() {
        c.batch("PRAGMA foreign_keys=OFF").map_err(|e| plain(e.0))?;
    }
    // On PostgreSQL a migration is a serializable transaction, and a server process of the
    // previous release may still be writing: when the database stops the migration because the
    // two collided, nothing was applied, and it is run again.
    let mut tries = 0;
    let r = loop {
        let r = apply_once(c, on, name, sql);
        if !matches!(r, Ok(true)) {
            let _ = c.rollback();
        }
        match r {
            Err(e) if on.postgres() && crate::postgres::retryable(&DbError(e.clone())) => {
                tries += 1;
                if tries >= 5 {
                    break Err(Failed { msg: e, collided: true });
                }
                std::thread::sleep(std::time::Duration::from_millis(40 * tries));
            }
            other => break other.map_err(plain),
        }
    };
    if !on.postgres() {
        c.batch("PRAGMA foreign_keys=ON").map_err(|e| plain(e.0))?;
    }
    r
}

fn apply_once<const PG: bool>(c: &mut dyn Conn, on: On<PG>, name: &str, sql: &str) -> Result<bool, String> {
    c.begin(true).map_err(err)?;
    // SQLite: the write lock is held from here, so a second process starting at the same
    // moment waits at its own `begin` and then finds the migration recorded.
    let mig = rt_table(on, "kumi_migrations");
    if !c.query(&format!("SELECT 1 FROM {mig} WHERE name = ?1"), &[name.into()]).map_err(err)?.is_empty() {
        return Ok(false);
    }
    c.batch(sql).map_err(err)?;
    match on.dialect() {
        Dialect::Sqlite => {
            let broken = c.query("PRAGMA foreign_key_check", &[]).map_err(err)?;
            if let Some(row) = broken.first() {
                let text = |i: usize| match row.get(i) {
                    Some(Val::Text(t)) => t.clone(),
                    Some(Val::Int(n)) => n.to_string(),
                    _ => "?".to_string(),
                };
                return Err(format!(
                    "it leaves {} row{} pointing at a row that does not exist (the first: {} row {} refers to {})",
                    broken.len(),
                    if broken.len() == 1 { "" } else { "s" },
                    text(0),
                    text(1),
                    text(2)
                ));
            }
        }
        // A migration may insert or copy rows with ids of their own (a table split, reference
        // rows): the next row the app inserts must get a free id, as after a seed.
        Dialect::Postgres => crate::postgres::sync_sequences(c).map_err(err)?,
    }
    record_in(c, on, name, sql, "run").map_err(err)?;
    c.commit().map_err(err)?;
    Ok(true)
}

/// Create the database on first start; afterwards apply the migrations it has not seen.
/// Refuses to run against a database it cannot bring to the binary's schema.
pub fn prepare(app: &App, cfg: &Config, backend: &dyn Backend) -> Result<(), String> {
    prepare_keeping(app, cfg, backend).map(drop)
}

/// `prepare`, handing back the connection it used, with nothing open on it. Closing a
/// connection takes a moment (the last one to a SQLite file also folds the write-ahead log
/// back into it), and a server that is starting has someone waiting for its first answer:
/// it closes this one on another thread.
///
/// For any app, also one whose tables another tool looks after (`[db] migrations = "external"`).
pub fn prepare_keeping(app: &App, cfg: &Config, backend: &dyn Backend) -> Result<Box<dyn Conn>, String> {
    prepare_with::<true, true>(app, cfg, backend)
}

/// `prepare_keeping` for an app that looks after its tables itself, which is nearly every
/// one: its release names this and does not carry the other way.
pub fn prepare_own(app: &App, cfg: &Config, backend: &dyn Backend) -> Result<Box<dyn Conn>, String> {
    prepare_with::<false, true>(app, cfg, backend)
}

/// `prepare_own` for an app on SQLite: nothing that only PostgreSQL needs is in it.
pub fn prepare_sqlite(app: &App, cfg: &Config, backend: &dyn Backend) -> Result<Box<dyn Conn>, String> {
    prepare_with::<false, false>(app, cfg, backend)
}

fn prepare_with<const EXTERNAL: bool, const PG: bool>(app: &App, cfg: &Config, backend: &dyn Backend) -> Result<Box<dyn Conn>, String> {
    crate::worker::check_mail(cfg.dev)?;
    // Messages name the database without any password in its URL.
    let db = &crate::http::redact_url(&cfg.db);
    if !PG && backend.dialect() == Dialect::Postgres {
        return Err("this build is for SQLite, and its start-up was not built for PostgreSQL (`setup::prepare_keeping`)".into());
    }
    let mut c = backend.connect_for_setup().map_err(err)?;
    let opts = crate::db::db_options();
    let on = On::<PG> { dialect: backend.dialect(), runtime_schema: opts.runtime_schema };
    let off = std::env::var("KUMI_MIGRATE").is_ok_and(|v| v == "off");
    let skip_lock = opts.external_migrations && off;
    if on.postgres() && !skip_lock {
        // Every statement of the app runs as the user the URL names. A superuser's statements
        // can read and write the server's files and run programs there: said once, at start.
        if c.query("SELECT current_setting('is_superuser')", &[]).ok().and_then(|r| r.into_iter().next()).and_then(|r| r.into_iter().next())
            == Some(Val::Text("on".into()))
        {
            crate::log::warn(
                "start",
                &format!(
                    "{db} signs this app in as a PostgreSQL superuser. Give it a role of its own: one that owns the app's schema and nothing else, with no SUPERUSER, CREATEROLE or CREATEDB and without pg_read_server_files, pg_write_server_files and pg_execute_server_program (docs/deploy.md, \"The database user\")"
                ),
            );
        }
        // One process at a time sets a schema up. The lock belongs to this connection and
        // goes with it, also when this process dies. When `[db] runtime_schema` is set in
        // external mode, key the lock on that runtime schema rather than `current_schema()`
        // (which is `public`), so separate apps sharing one database do not block each other.
        let rt_schema = crate::db::db_options().runtime_schema;
        let (try_sql, wait_sql, lock_args): (&str, &str, Vec<Val>) = match rt_schema {
            Some(rs) => (
                "SELECT pg_try_advisory_lock(?1::int, hashtext(?2::text))",
                "SELECT pg_advisory_lock(?1::int, hashtext(?2::text))",
                vec![Val::Int(SETUP_LOCK), Val::Text(rs.to_string())],
            ),
            None => (
                "SELECT pg_try_advisory_lock(?1::int, hashtext(current_schema()::text))",
                "SELECT pg_advisory_lock(?1::int, hashtext(current_schema()::text))",
                vec![Val::Int(SETUP_LOCK)],
            ),
        };
        let got = c.query(try_sql, &lock_args).map_err(err)?;
        if got.first().and_then(|r| r.first()) == Some(&Val::Int(0)) {
            crate::log::info("database", &format!("another process is setting {db} up; waiting for it to finish"));
            c.query(wait_sql, &lock_args).map_err(err)?;
        }
    }
    let done = prepare_locked::<EXTERNAL, PG>(app, db, on, &mut *c);
    if on.postgres() && !skip_lock {
        let _ = c.rollback();
        let _ = c.query("SELECT pg_advisory_unlock_all()", &[]);
    }
    done.map(|()| c)
}

fn prepare_locked<const EXTERNAL: bool, const PG: bool>(app: &App, db: &str, on: On<PG>, c: &mut dyn Conn) -> Result<(), String> {
    let want = sha(app.schema);
    let sys_want = crate::sysschema::stamp();
    let off = std::env::var("KUMI_MIGRATE").is_ok_and(|v| v == "off");
    let opts = crate::db::db_options();
    if opts.external_migrations {
        if !EXTERNAL {
            return Err("the tables of this app are managed by another tool, and its start-up was not built for that (`setup::prepare_keeping`)".into());
        }
        return prepare_external(app, db, on, c, &sys_want, off);
    }
    let baseline = std::env::var("KUMI_BASELINE").ok().filter(|v| !v.is_empty());
    let meta = rt_table(on, "kumi_meta");
    let mig = rt_table(on, "kumi_migrations");
    // Fast path for warm restarts: when schema, system tables and migrations all match
    // what is already recorded in `kumi_meta`, skip scanning every table and column.
    if baseline.is_none()
        && let Ok(rows) = c.query(&format!("SELECT key, value FROM {meta} WHERE key IN ('schema', 'sysschema')"), &[])
    {
        let mut got_schema = None;
        let mut got_sys = None;
        for r in rows {
            if let (Some(Val::Text(k)), Some(Val::Text(v))) = (r.first(), r.get(1)) {
                match k.as_str() {
                    "schema" => got_schema = Some(v.clone()),
                    "sysschema" => got_sys = Some(v.clone()),
                    _ => {}
                }
            }
        }
        if got_schema.as_deref() == Some(want.as_str()) && got_sys.as_deref() == Some(sys_want.as_str()) {
            if app.migrations.is_empty() {
                if let Ok(rows) = c.query(&format!("SELECT 1 FROM {mig} LIMIT 1"), &[])
                    && rows.is_empty()
                {
                    return Ok(());
                }
            } else if let Ok(rows) = c.query(&format!("SELECT name, checksum FROM {mig} ORDER BY name"), &[]) {
                let applied: Vec<(String, String)> = rows
                    .into_iter()
                    .filter_map(|r| match (r.first(), r.get(1)) {
                        (Some(Val::Text(n)), Some(Val::Text(s))) => Some((n.clone(), s.clone())),
                        _ => None,
                    })
                    .collect();
                if let Ok(p) = plan(db, app.migrations, &want, &want, &applied, None)
                    && p.pending.is_empty()
                    && p.adopt.is_empty()
                    && p.note.is_none()
                {
                    return Ok(());
                }
            }
        }
    }
    prepare_slow(app, db, on, c, want, sys_want, off, baseline)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn prepare_slow<const PG: bool>(
    app: &App,
    db: &str,
    on: On<PG>,
    c: &mut dyn Conn,
    want: String,
    sys_want: String,
    off: bool,
    baseline: Option<String>,
) -> Result<(), String> {
    let names = |list: &[usize]| list.iter().map(|i| app.migrations[*i].0).collect::<Vec<_>>().join(", ");
    let meta = rt_table(on, "kumi_meta");
    let mig = rt_table(on, "kumi_migrations");
    let mut app_have = tables(c, on).map_err(err)?;
    let mut sys_have = match on.own_schema() {
        Some(rs) => tables_in_pg_schema(c, rs).map_err(err)?,
        _ => app_have.clone(),
    };
    let mut from = created_from(c, on, &sys_have, db)?;
    let mut baseline = baseline.as_deref();
    if from.is_none() {
        let foreign: Vec<&str> = match on.own_schema() {
            Some(_) => {
                // Multi-service shared Postgres: only tables declared by THIS service's schema.sql
                // count as pre-existing tables requiring KUMI_BASELINE; sibling services' tables in
                // `public` are left alone.
                let mine = declared_table_names(app.schema);
                app_have.keys().filter(|t| !t.starts_with("kumi_") && mine.iter().any(|m| m == *t)).map(String::as_str).collect()
            }
            _ => app_have.keys().filter(|t| !t.starts_with("kumi_")).map(String::as_str).collect(),
        };
        if foreign.is_empty() {
            // An empty database (or fresh service on a shared Postgres DB). `KUMI_MIGRATE=off` is about databases that exist.
            if create(c, on, app, &want, db)? {
                if let Some(b) = baseline {
                    crate::log::warn(
                        "database",
                        &format!(
                            "KUMI_BASELINE={b} is ignored: {db} was empty and has been created from schema.sql, with every migration recorded as applied. Remove it from the environment."
                        ),
                    );
                }
                return Ok(());
            }
        } else {
            // Tables, but no server of this app has ever set this database up: a restore
            // without the runtime's tables, or a schema loaded by hand. Only the operator
            // knows what it holds.
            let listed = format!("{}{}", foreign.iter().take(8).copied().collect::<Vec<_>>().join(", "), if foreign.len() > 8 { ", ..." } else { "" });
            let Some(b) = baseline else {
                let which = match app.migrations.last() {
                    Some((last, _)) => format!(
                        "KUMI_BASELINE=<the last migration it already has> (this build's migrations: {}; the newest is {last}), or KUMI_BASELINE=schema.sql if its tables are exactly this build's schema.sql",
                        names(&(0..app.migrations.len()).collect::<Vec<_>>())
                    ),
                    None => "KUMI_BASELINE=schema.sql if its tables are exactly this build's schema.sql".to_string(),
                };
                return Err(format!(
                    "{db} already has tables ({listed}) but was not set up by this app: it holds no record of a schema or of migrations. Nothing was changed. If these are this app's tables (a restored backup, or a schema loaded by hand), say for one start what the database already has: {which}. Nothing checks that statement, so compare the tables first. Otherwise point KUMI_DB at an empty database."
                ));
            };
            let adopt: Vec<usize> = if b == "schema.sql" {
                (0..app.migrations.len()).collect()
            } else {
                match app.migrations.iter().position(|(n, _)| *n == b) {
                    Some(at) => (0..=at).collect(),
                    None => {
                        return Err(format!(
                            "KUMI_BASELINE={b} names no migration of this build, and is not `schema.sql`. Nothing was changed. The migrations are: {}",
                            if app.migrations.is_empty() { "none".to_string() } else { names(&(0..app.migrations.len()).collect::<Vec<_>>()) }
                        ));
                    }
                }
            };
            let what = if b == "schema.sql" { "everything in schema.sql".to_string() } else { format!("everything up to and including {b}") };
            if off {
                return Err(format!(
                    "{db} has tables but no record of a schema, and KUMI_BASELINE says it has {what}. Recording that is a change, and KUMI_MIGRATE=off allows none: nothing was changed. Start once without KUMI_MIGRATE=off."
                ));
            }
            // Until the migrations after `b` have run, the database is at no schema.sql this build knows.
            let stands_at = if b == "schema.sql" { want.clone() } else { format!("baseline {b}") };
            if let Some(rs) = on.own_schema() {
                ensure_pg_runtime_schema(c, rs)?;
            }
            c.begin(true).map_err(err)?;
            let r = (|| -> Result<(), DbError> {
                install_sys_in_tx(c, on, true)?;
                c.exec(&format!("INSERT INTO {meta} (key, value) VALUES ('schema', ?1)"), &[stands_at.as_str().into()])?;
                for i in &adopt {
                    record_in(c, on, app.migrations[*i].0, app.migrations[*i].1, "baseline")?;
                }
                c.commit()
            })();
            if let Err(e) = r {
                let _ = c.rollback();
                return Err(e.0);
            }
            crate::log::info("database", &format!("{db} is taken to have {what}, as KUMI_BASELINE says; that is recorded now. Remove KUMI_BASELINE."));
            baseline = None;
        }
        // Set up by now, by this process or by one that started at the same moment.
        app_have = tables(c, on).map_err(err)?;
        sys_have = match on.own_schema() {
            Some(rs) => tables_in_pg_schema(c, rs).map_err(err)?,
            _ => app_have.clone(),
        };
        from = created_from(c, on, &sys_have, db)?;
    }
    let Some(created_from) = from else { return Err(format!("{db}: the database could not be set up: kumi_meta holds no schema checksum")) };
    let missing = crate::sysschema::missing(&sys_have);
    let applied: Vec<(String, String)> = match sys_have.contains_key("kumi_migrations") {
        false => Vec::new(),
        true => c
            .query(&format!("SELECT name, checksum FROM {mig} ORDER BY name"), &[])
            .map_err(err)?
            .into_iter()
            .filter_map(|r| match (r.first(), r.get(1)) {
                (Some(Val::Text(n)), Some(Val::Text(s))) => Some((n.clone(), s.clone())),
                _ => None,
            })
            .collect(),
    };
    let p = plan(db, app.migrations, &created_from, &want, &applied, baseline)?;
    if let Some(note) = &p.note {
        crate::log::info("database", note);
    }
    let count = |n: usize| if n == 1 { "" } else { "s" };
    if off && !p.pending.is_empty() && p.adopt.is_empty() && missing.is_empty() {
        return Err(format!(
            "{db} has {} pending migration{}: {}. Nothing was applied, because KUMI_MIGRATE=off. Start without it to apply them.",
            p.pending.len(),
            count(p.pending.len()),
            names(&p.pending)
        ));
    }
    if off && (!p.pending.is_empty() || !p.adopt.is_empty() || !missing.is_empty()) {
        let mut needs = Vec::new();
        if !missing.is_empty() {
            needs.push(format!("this version of the runtime adds to its own tables ({})", missing.join(", ")));
        }
        if !p.adopt.is_empty() {
            needs.push(format!("{} would be recorded as already there", names(&p.adopt)));
        }
        if !p.pending.is_empty() {
            needs.push(format!("{} pending migration{} would be applied ({})", p.pending.len(), count(p.pending.len()), names(&p.pending)));
        }
        return Err(format!(
            "{db} needs changes before this build can serve it: {}. Nothing was changed, because KUMI_MIGRATE=off. Start without it to make them.",
            needs.join("; ")
        ));
    }
    if !missing.is_empty() || !sys_have.contains_key("kumi_migrations") {
        if let Some(rs) = on.own_schema() {
            ensure_pg_runtime_schema(c, rs)?;
        }
        c.begin(true).map_err(err)?;
        let r = install_sys_in_tx(c, on, !sys_have.contains_key("kumi_migrations")).and_then(|()| c.commit());
        if let Err(e) = r {
            let _ = c.rollback();
            return Err(e.0);
        }
    }
    if !p.adopt.is_empty() {
        c.begin(true).map_err(err)?;
        let r = (|| {
            for i in &p.adopt {
                record_in(c, on, app.migrations[*i].0, app.migrations[*i].1, "baseline")?;
            }
            c.commit()
        })();
        if let Err(e) = r {
            let _ = c.rollback();
            return Err(e.0);
        }
        crate::log::info("database", &format!("{db} already has {}; recorded without running", names(&p.adopt)));
    }
    for (n, i) in p.pending.iter().enumerate() {
        let (name, sql) = app.migrations[*i];
        let started = std::time::Instant::now();
        match apply_in(c, on, name, sql) {
            Ok(true) => crate::log::info("database", &format!("applied migration {name} ({} ms)", started.elapsed().as_millis())),
            Ok(false) => {}
            Err(e) => {
                let before = match n {
                    0 => String::new(),
                    _ => format!(" The migrations before it ({}) were applied and stay applied.", names(&p.pending[..n])),
                };
                return Err(match e.collided {
                    true => format!(
                        "migration {name} could not be applied to {db}: the database stopped it every time because it collided with writes from other connections ({}). Nothing is wrong with the migration, and nothing of it was applied. The server did not start.{before} Start it again; if another process is writing heavily to the tables this migration changes, stop that process first.",
                        e.msg.lines().next().unwrap_or_default()
                    ),
                    false => format!(
                        "migration {name} failed on {db} and was rolled back: {}. The server did not start.{before} Fix the cause, or change {name} (it is not recorded as applied), build and start again.",
                        e.msg
                    ),
                });
            }
        }
    }
    if created_from != want && !off {
        c.exec(&format!("UPDATE {meta} SET value = ?1 WHERE key = 'schema'"), &[want.as_str().into()]).map_err(err)?;
    }
    if !off {
        let _ = c.exec(
            &format!("INSERT INTO {meta} (key, value) VALUES ('sysschema', ?1) ON CONFLICT (key) DO UPDATE SET value = excluded.value"),
            &[sys_want.as_str().into()],
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: (&str, &str) = ("0001_init.sql", "-- kumi:baseline aaaa\nCREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    const B: (&str, &str) = ("0002_more.sql", "ALTER TABLE t ADD COLUMN n INTEGER;\n");
    const C: (&str, &str) = ("0003_last.sql", "CREATE INDEX t_n ON t (n);\n");

    fn applied(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(n, sql)| (n.to_string(), checksum(sql))).collect()
    }

    #[test]
    fn pending_migrations_include_earlier_files_from_parallel_branches() {
        let p = plan("app.db", &[A, B, C], "x", "want", &applied(&[A]), None).unwrap();
        assert_eq!(p, Plan { adopt: vec![], pending: vec![1, 2], note: None });
        let p = plan("app.db", &[A, B, C], "x", "want", &applied(&[A, B, C]), None).unwrap();
        assert!(p.pending.is_empty() && p.adopt.is_empty());
        let late = ("0002_a.sql", "CREATE TABLE other(id INTEGER PRIMARY KEY);");
        let p = plan("app.db", &[A, late, B, C], "x", "want", &applied(&[A, B, C]), None).unwrap();
        assert_eq!(p.pending, [1]);
    }

    #[test]
    fn a_changed_or_unknown_applied_migration_is_refused() {
        let changed = [(A.0.to_string(), checksum("something else"))];
        let e = plan("app.db", &[A, B], "x", "want", &changed, None).unwrap_err();
        assert!(e.contains("0001_init.sql was changed after it was applied"), "{e}");
        let e = plan("app.db", &[A], "x", "want", &applied(&[A, B]), None).unwrap_err();
        assert!(e.contains("0002_more.sql, which this build does not contain"), "{e}");
        let e = plan("app.db", &[], "x", "want", &applied(&[A]), None).unwrap_err();
        assert!(e.contains("this build has no migrations"), "{e}");
        // Line endings are not an edit.
        assert_eq!(checksum("a\r\nb\r\n"), checksum("a\nb\n"));
    }

    #[test]
    fn a_database_older_than_the_migrations_is_adopted_only_on_evidence() {
        // Created from the schema.sql the first migration names.
        let p = plan("app.db", &[A, B, C], "aaaa", "want", &[], None).unwrap();
        assert_eq!((p.adopt, p.pending), (vec![0], vec![1, 2]));
        // Created from exactly today's schema.sql: it has everything.
        let p = plan("app.db", &[B, C], "want", "want", &[], None).unwrap();
        assert_eq!((p.adopt, p.pending), (vec![0, 1], vec![]));
        // Anything else is not guessed at.
        let e = plan("app.db", &[A, B, C], "bbbb", "want", &[], None).unwrap_err();
        assert!(e.contains("no migration names as its baseline") && e.contains("KUMI_BASELINE"), "{e}");
        // The operator may say where it stands, once.
        let p = plan("app.db", &[A, B, C], "bbbb", "want", &[], Some("0002_more.sql")).unwrap();
        assert_eq!((p.adopt, p.pending), (vec![0, 1], vec![2]));
        assert!(plan("app.db", &[A, B], "bbbb", "want", &[], Some("nope.sql")).is_err());
        let p = plan("app.db", &[A, B], "bbbb", "want", &applied(&[A]), Some("0002_more.sql")).unwrap();
        assert!(p.adopt.is_empty() && p.pending == vec![1] && p.note.unwrap().contains("ignored"));
    }

    #[test]
    fn an_app_without_migrations_runs_only_against_its_own_schema() {
        assert_eq!(plan("app.db", &[], "want", "want", &[], None).unwrap(), Plan::default());
        let e = plan("app.db", &[], "old", "want", &[], None).unwrap_err();
        assert!(e.contains("no migrations to bring the database along") && e.contains("kumi migrate baseline"), "{e}");
    }

    #[test]
    fn baseline_marks_are_read_from_the_leading_comments_only() {
        assert_eq!(baselines("-- first migration\n-- kumi:baseline abc (note)\n\nCREATE TABLE t (id INTEGER);\n-- kumi:baseline def\n"), vec!["abc"]);
        assert!(baselines("CREATE TABLE t (id INTEGER);").is_empty());
    }
}
