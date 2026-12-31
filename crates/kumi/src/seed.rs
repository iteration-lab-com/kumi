//! The seed file is loaded into the schema by the check, the way a new database gets it at
//! start: after `schema.sql`, inside one transaction. A seed that no longer fits the schema
//! is then an error with a code, the file's name and the statement, before any test runs.
//!
//! The same load says which ids the seed gives its rows. A property test's inputs name them
//! (`codegen`): a generated call that names no row that exists tests very little.
use crate::diag::Diags;
use crate::spec::App;
use rusqlite::Connection;
use rusqlite::fallible_iterator::FallibleIterator;

/// A statement of the seed that the database refused.
pub struct Failure {
    /// Which statement, counted from 1.
    pub at: usize,
    /// How the statement begins.
    pub begins: String,
    pub msg: String,
}

/// How many ids of one table go into the pool, and how many the pool holds at most. A test
/// walks through the pool one sequence at a time, so it stays small.
pub const IDS_PER_TABLE: usize = 8;
const POOL: usize = 8;

/// The ids a property test names: the lowest ones the seed gave, across tables.
pub fn pool(per_table: Vec<Vec<i64>>) -> Vec<i64> {
    let mut all: Vec<i64> = per_table.into_iter().flatten().collect();
    all.sort_unstable();
    all.dedup();
    all.truncate(POOL);
    all
}

/// The first line's worth of a statement, on one line.
pub fn begins(statement: &str) -> String {
    // Comments in front of it are not the statement.
    let mut statement = statement.trim_start();
    loop {
        statement = match statement {
            s if s.starts_with("--") => s.split_once('\n').map_or("", |(_, rest)| rest).trim_start(),
            s if s.starts_with("/*") => s.split_once("*/").map_or("", |(_, rest)| rest).trim_start(),
            _ => break,
        };
    }
    let flat: String = statement.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= 110 { flat } else { format!("{}...", flat.chars().take(110).collect::<String>()) }
}

/// Report a seed that does not load. `file` is the seed file as kumi.toml names it.
pub fn report(file: &str, f: &Failure, d: &mut Diags) {
    let lower = f.msg.to_ascii_lowercase();
    // `t.c` as SQLite names a column in a failure, or PostgreSQL's `column "c" of relation "t"`.
    let named = || -> Option<(String, String)> {
        if let Some((_, rest)) = f.msg.split_once("constraint failed: ") {
            let (t, c) = rest.split([',', ' ']).next()?.split_once('.')?;
            return Some((t.to_string(), c.to_string()));
        }
        let (_, rest) = f.msg.split_once("column \"")?;
        let (c, rest) = rest.split_once('"')?;
        let (_, rest) = rest.split_once("relation \"")?;
        Some((rest.split_once('"')?.0.to_string(), c.to_string()))
    };
    let fix = if lower.contains("transaction") {
        "remove BEGIN, COMMIT and ROLLBACK from the seed: a new database loads it inside one transaction, together with schema.sql".to_string()
    } else if lower.contains("values were supplied") || lower.contains("values for") || lower.contains("target columns") || lower.contains("more expressions") {
        format!(
            "this INSERT no longer gives one value per column (a column was added to or removed from the table in schema.sql): name its columns, `INSERT INTO t (a, b) VALUES (1, 2)`, in {file}, and give every row a value for each. A new column that should not need one gets a DEFAULT in schema.sql or is left nullable"
        )
    } else if lower.contains("no column") || lower.contains("no such column") || lower.contains("does not exist") || lower.contains("no such table") {
        format!("schema.sql no longer has what this statement names: change the statement in {file} to the tables and columns of schema.sql as it is now")
    } else if lower.contains("not null") || lower.contains("not-null") {
        match named() {
            Some((t, c)) => format!(
                "`{t}.{c}` is NOT NULL in schema.sql and this statement gives it no value. Either add `{c}` to the statement's column list in {file} with a value in every row, or give the column a default in schema.sql (`{c} ... NOT NULL DEFAULT <value>`), or make it nullable"
            ),
            None => format!(
                "give the column a value in this statement of {file} (a NOT NULL column that schema.sql gained needs one in every seeded row), or give it a DEFAULT in schema.sql"
            ),
        }
    } else if lower.contains("foreign key") {
        format!("a row of this statement points at a row that is not there: insert the row it refers to earlier in {file}, or correct the id it names")
    } else if lower.contains("unique") || lower.contains("duplicate key") {
        match named() {
            Some((t, c)) => format!("two seeded rows have the same `{t}.{c}`, which schema.sql does not allow: change one of them in {file}"),
            None => format!("two seeded rows have the same value where schema.sql says UNIQUE or PRIMARY KEY: change one of them in {file}"),
        }
    } else if lower.contains("check constraint") {
        format!("a row of this statement breaks a CHECK of schema.sql: give it a value the CHECK allows in {file} (or widen the CHECK if the value is right)")
    } else {
        format!("change this statement of {file} so that its rows fit schema.sql; rows it refers to must come earlier in the file")
    };
    d.fix("E111", file, format!("does not load into schema.sql: statement {}, `{}`: {}", f.at, f.begins, f.msg), fix);
}

/// Statements of an SQLite script, split at the semicolons outside strings, quoted names and
/// comments. Only used to show a statement the database could not even prepare; what is run
/// is split by SQLite itself.
fn sqlite_statements(sql: &str) -> Vec<&str> {
    let b = sql.as_bytes();
    let (mut out, mut start, mut i) = (Vec::new(), 0, 0);
    while i < b.len() {
        match b[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
            }
            b'[' => {
                while i < b.len() && b[i] != b']' {
                    i += 1;
                }
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
            }
            b';' => {
                out.push(&sql[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&sql[start.min(sql.len())..]);
    // A piece that holds only white space and comments is no statement.
    out.into_iter().filter(|s| s.lines().any(|l| !l.trim().is_empty() && !l.trim_start().starts_with("--"))).collect()
}

/// Load one or more `(file, sql)` seed fragments into an SQLite database made from `schema`
/// inside a single transaction. On success, returns the pooled ids; on failure, returns the
/// failing fragment's file name and the statement details within that file.
fn load_sqlite_parts(schema: &str, parts: &[(&str, &str)]) -> Result<Vec<i64>, (String, Failure)> {
    let internal = |e: rusqlite::Error| (String::new(), Failure { at: 0, begins: String::new(), msg: e.to_string() });
    let conn = Connection::open_in_memory().map_err(internal)?;
    // As the runtime opens a database: foreign keys are enforced.
    conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(internal)?;
    conn.execute_batch(&kumi_rt::sysschema::system_schema(kumi_rt::db::Dialect::Sqlite)).map_err(internal)?;
    // A schema that does not load is the SQL check's to report (E108).
    conn.execute_batch(schema).map_err(internal)?;
    conn.execute_batch("BEGIN").map_err(internal)?;
    let now = kumi_rt::run::now_ms();
    for (file, seed) in parts {
        let expanded = kumi_rt::time::expand_seed_clock(seed, now);
        let mut batch = rusqlite::Batch::new(&conn, &expanded);
        let mut n = 0;
        loop {
            n += 1;
            let fail =
                |text: String, e: rusqlite::Error| ((*file).to_string(), Failure { at: n, begins: begins(&text), msg: e.to_string().replace('\n', " ") });
            match batch.next() {
                Ok(None) => break,
                Ok(Some(mut st)) => {
                    let text = st.expanded_sql().unwrap_or_default();
                    let mut rows = st.raw_query();
                    loop {
                        match rows.next() {
                            Ok(Some(_)) => {}
                            Ok(None) => break,
                            Err(e) => return Err(fail(text, e)),
                        }
                    }
                }
                // It did not prepare, so SQLite hands back no statement: show ours.
                Err(e) => return Err(fail(sqlite_statements(seed).get(n - 1).copied().unwrap_or("").to_string(), e)),
            }
        }
    }
    // Ids: the tables with one integer primary key column.
    let mut per_table = Vec::new();
    let tables: Vec<String> = {
        let mut st = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'kumi_%' ORDER BY name")
            .map_err(internal)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(internal)?;
        rows.collect::<Result<_, _>>().map_err(internal)?
    };
    for t in tables {
        let quoted = t.replace('"', "\"\"");
        let keys: Vec<(String, String)> = {
            let mut st = conn.prepare(&format!("SELECT name, type FROM pragma_table_info('{}') WHERE pk > 0", t.replace('\'', "''"))).map_err(internal)?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(internal)?;
            rows.collect::<Result<_, _>>().map_err(internal)?
        };
        let [(col, ty)] = keys.as_slice() else { continue };
        if !ty.to_ascii_uppercase().contains("INT") {
            continue;
        }
        let col = col.replace('"', "\"\"");
        let Ok(mut st) = conn.prepare(&format!("SELECT \"{col}\" FROM \"{quoted}\" WHERE typeof(\"{col}\") = 'integer' ORDER BY 1 LIMIT {IDS_PER_TABLE}"))
        else {
            continue;
        };
        if let Ok(rows) = st.query_map([], |r| r.get::<_, i64>(0)) {
            per_table.push(rows.flatten().collect());
        }
    }
    Ok(pool(per_table))
}

/// Load `seed` into an SQLite database made from `schema`. On success, the ids it gave.
fn load_sqlite(schema: &str, seed: &str) -> Result<Vec<i64>, Failure> {
    load_sqlite_parts(schema, &[("", seed)]).map_err(|(_, f)| f)
}

/// The ids a seed gives in a schema, when it loads into it.
pub fn ids(schema: &str, seed: &str) -> Option<Vec<i64>> {
    load_sqlite(schema, seed).ok()
}

/// Check the seed of an SQLite app and note its ids. (For PostgreSQL the check is in `pg`,
/// with the connection and the remembered results of the other checks.)
pub fn check(app: &mut App, d: &mut Diags) {
    if !app.seed_parts.is_empty() {
        let parts: Vec<(&str, &str)> = app.seed_parts.iter().map(|(f, s)| (f.as_str(), s.as_str())).collect();
        match load_sqlite_parts(&app.schema, &parts) {
            Ok(ids) => app.seed_ids = ids,
            // Statement 0: the database could not be prepared at all, which the SQL check reports.
            Err((_, f)) if f.at == 0 => {}
            Err((file, f)) => report(&file, &f, d),
        }
        return;
    }
    let (Some(seed), Some(file)) = (&app.seed, &app.seed_file) else { return };
    match load_sqlite(&app.schema, seed) {
        Ok(ids) => app.seed_ids = ids,
        // Statement 0: the database could not be prepared at all, which the SQL check reports.
        Err(f) if f.at == 0 => {}
        Err(f) => report(file, &f, d),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
        CREATE TABLE tickets (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL REFERENCES users (id), subject TEXT NOT NULL);
        CREATE TABLE tags (name TEXT PRIMARY KEY);";

    #[test]
    fn a_seed_that_fits_gives_its_ids() {
        let ids = load_sqlite(
            SCHEMA,
            "INSERT INTO users (id, name) VALUES (1, 'a'), (2, 'b'), (40, 'c');\n-- a comment; with a semicolon\nINSERT INTO tickets (id, owner_id, subject) VALUES (1, 2, 'x; y'), (7, 40, 'z');\nINSERT INTO tags (name) VALUES ('red');\n",
        );
        assert_eq!(ids.ok(), Some(vec![1, 2, 7, 40]));
        // No rows, no ids; and the pool stays small however many rows there are.
        assert_eq!(load_sqlite(SCHEMA, "").ok(), Some(vec![]));
        let many: String = (1..=50).map(|n| format!("INSERT INTO users (id, name) VALUES ({n}, 'u');")).collect();
        assert_eq!(load_sqlite(SCHEMA, &many).ok(), Some((1..=8).collect::<Vec<i64>>()));
    }

    #[test]
    fn the_statement_that_does_not_load_is_named() {
        // A row that breaks a constraint: the statement as SQLite ran it.
        let f = load_sqlite(
            SCHEMA,
            "INSERT INTO users (id, name) VALUES (1, 'a');\nINSERT INTO tickets (id, owner_id, subject)\n  VALUES (1, 9, 'nobody owns this');",
        )
        .err()
        .unwrap();
        assert_eq!((f.at, f.begins.as_str()), (2, "INSERT INTO tickets (id, owner_id, subject) VALUES (1, 9, 'nobody owns this');"));
        assert!(f.msg.contains("FOREIGN KEY"), "{}", f.msg);
        // A column that is gone: SQLite cannot prepare it, and the statement is still shown.
        let f = load_sqlite(SCHEMA, "INSERT INTO users (id, name) VALUES (1, 'a; b'); -- one\nINSERT INTO tickets (id, owner_id, title) VALUES (1, 1, 'x');")
            .err()
            .unwrap();
        assert_eq!(f.at, 2);
        assert!(f.begins.contains("INSERT INTO tickets (id, owner_id, title)") && f.msg.contains("title"), "{} / {}", f.begins, f.msg);
        // The seed is loaded inside a transaction, as at start: it cannot hold its own.
        let f = load_sqlite(SCHEMA, "BEGIN;\nINSERT INTO users (id, name) VALUES (1, 'a');\nCOMMIT;").err().unwrap();
        assert!(f.at == 1 && f.msg.contains("transaction"), "{} {}", f.at, f.msg);
        let mut d = Diags::default();
        report("seed.sql", &f, &mut d);
        assert!(
            d.list[0].code == "E111" && d.list[0].file == "seed.sql" && d.list[0].fix.as_deref().is_some_and(|x| x.contains("remove BEGIN")),
            "{:?}",
            d.list
        );
    }

    #[test]
    fn seed_parts_pinpoint_the_failing_fragment_file() {
        let ok = load_sqlite_parts(
            SCHEMA,
            &[
                ("seed.sql", "INSERT INTO users (id, name) VALUES (1, 'a');"),
                ("seed/01_tickets.sql", "INSERT INTO tickets (id, owner_id, subject) VALUES (5, 1, 'hi');"),
            ],
        );
        assert_eq!(ok.ok(), Some(vec![1, 5]));
        let (file, f) = load_sqlite_parts(
            SCHEMA,
            &[
                ("seed.sql", "INSERT INTO users (id, name) VALUES (1, 'a');"),
                ("seed/01_tickets.sql", "INSERT INTO tickets (id, owner_id, subject) VALUES (5, 99, 'orphan');"),
            ],
        )
        .err()
        .unwrap();
        assert_eq!((file.as_str(), f.at), ("seed/01_tickets.sql", 1));
        assert!(f.msg.contains("FOREIGN KEY"), "{}", f.msg);
    }
}
