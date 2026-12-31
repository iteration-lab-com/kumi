//! Tables the runtime itself owns, written once for every dialect.
use crate::db::{Conn, DbError, Dialect};

/// `{id}` is an auto-assigned integer primary key in the dialect at hand.
///
/// `kumi_jobs` and `kumi_outbox` carry a claim: `claimed_ms` and `claimed_by` are set by
/// the worker that is about to run the job or send the message, and cleared when it is done
/// or has failed (see `worker`). `retry_ms` is when a message that failed is tried again.
///
/// `kumi_schedules` holds one row per scheduled job: its schedule as written, when it is next
/// due, when it was last queued and the queue row that run got.
///
/// `kumi_http` holds the requests to other servers that scripts stored for sending after
/// their commit (`outbound`), claimed and retried like a message. `secret` and `header` are
/// names, never values.
///
/// `kumi_session_ends` holds, per user, the time before which their sessions no longer
/// count (`Session::end_all`, the dashboard): one row per user whose sessions were ended in
/// the last weeks, read into memory by a server that checks it (`server::SessionEnds`).
///
/// `kumi_files` holds one row per kept file (`files`): the hash its bytes are stored
/// under, its size, the content type it is served as, its name for display, the script
/// that kept it and when. The id is the one a script was given to store in its own rows.
///
/// `kumi_calls` is the call log, filled only when it is switched on. `seed` and `input` are
/// what replaying a call needs besides its time; nothing writes them yet.
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS kumi_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS kumi_outbox (id {id}, to_addr TEXT NOT NULL, subject TEXT NOT NULL, body TEXT NOT NULL,
  created_ms BIGINT NOT NULL, sent_ms BIGINT, attempts INTEGER NOT NULL DEFAULT 0, error TEXT,
  claimed_ms BIGINT, claimed_by TEXT, retry_ms BIGINT, html_body TEXT, reply_to TEXT, list_unsubscribe TEXT,
  from_addr TEXT, tags TEXT, idem_key TEXT, provider_id TEXT);
CREATE TABLE IF NOT EXISTS kumi_jobs (id {id}, script TEXT NOT NULL, payload TEXT NOT NULL, run_at_ms BIGINT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0, done_ms BIGINT, error TEXT, claimed_ms BIGINT, claimed_by TEXT, dedupe_key TEXT,
  max_attempts INTEGER, conc_key TEXT, conc_limit INTEGER, step TEXT, output TEXT, duration_ms BIGINT);
CREATE INDEX IF NOT EXISTS kumi_jobs_due ON kumi_jobs (run_at_ms) WHERE done_ms IS NULL;
CREATE INDEX IF NOT EXISTS kumi_outbox_due ON kumi_outbox (id) WHERE sent_ms IS NULL;
CREATE TABLE IF NOT EXISTS kumi_schedules (script TEXT PRIMARY KEY, spec TEXT NOT NULL, next_ms BIGINT NOT NULL,
  last_ms BIGINT, last_job BIGINT, paused BIGINT);
CREATE TABLE IF NOT EXISTS kumi_calls (id {id}, at_ms BIGINT NOT NULL, kind TEXT NOT NULL, script TEXT NOT NULL,
  actor_id BIGINT, status INTEGER NOT NULL, error TEXT, micros BIGINT NOT NULL, seed BIGINT, input TEXT);
CREATE INDEX IF NOT EXISTS kumi_calls_script ON kumi_calls (script, id);
CREATE INDEX IF NOT EXISTS kumi_calls_at ON kumi_calls (at_ms);
CREATE TABLE IF NOT EXISTS kumi_http (id {id}, script TEXT NOT NULL, method TEXT NOT NULL, url TEXT NOT NULL, ctype TEXT NOT NULL,
  body TEXT NOT NULL, idem_key TEXT NOT NULL, secret TEXT, header TEXT, created_ms BIGINT NOT NULL, sent_ms BIGINT, status INTEGER,
  attempts INTEGER NOT NULL DEFAULT 0, error TEXT, claimed_ms BIGINT, claimed_by TEXT, retry_ms BIGINT, own_headers TEXT);
CREATE INDEX IF NOT EXISTS kumi_http_due ON kumi_http (id) WHERE sent_ms IS NULL;
CREATE TABLE IF NOT EXISTS kumi_session_ends (user_id BIGINT PRIMARY KEY, not_before_ms BIGINT NOT NULL);
CREATE TABLE IF NOT EXISTS kumi_files (id BIGINT PRIMARY KEY, hash TEXT NOT NULL, size BIGINT NOT NULL, type TEXT NOT NULL,
  name TEXT NOT NULL, script TEXT NOT NULL, kept_ms BIGINT NOT NULL);
CREATE INDEX IF NOT EXISTS kumi_files_hash ON kumi_files (hash);
CREATE TABLE IF NOT EXISTS kumi_ratelimits (bucket TEXT NOT NULL, who TEXT NOT NULL, window_end_ms BIGINT NOT NULL,
  hits INTEGER NOT NULL, PRIMARY KEY (bucket, who));
CREATE INDEX IF NOT EXISTS kumi_ratelimits_exp ON kumi_ratelimits (window_end_ms);
";

/// Indexes on columns a database made by an earlier version gets from `ADDED` first.
const LATER_INDEXES: &str = "
CREATE INDEX IF NOT EXISTS kumi_jobs_claimed ON kumi_jobs (claimed_ms) WHERE claimed_ms IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS kumi_jobs_dedupe ON kumi_jobs (script, dedupe_key) WHERE dedupe_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS kumi_jobs_conc ON kumi_jobs (script, conc_key) WHERE done_ms IS NULL AND claimed_ms IS NOT NULL;
";

/// Columns that were added to a system table after the first release: `(table, column, type)`.
/// A database created before them gets them at the next start (`install`).
const ADDED: &[(&str, &str, &str)] = &[
    ("kumi_jobs", "claimed_ms", "BIGINT"),
    ("kumi_jobs", "claimed_by", "TEXT"),
    ("kumi_jobs", "dedupe_key", "TEXT"),
    ("kumi_jobs", "max_attempts", "INTEGER"),
    ("kumi_jobs", "conc_key", "TEXT"),
    ("kumi_jobs", "conc_limit", "INTEGER"),
    ("kumi_jobs", "step", "TEXT"),
    ("kumi_jobs", "output", "TEXT"),
    ("kumi_jobs", "duration_ms", "BIGINT"),
    ("kumi_outbox", "claimed_ms", "BIGINT"),
    ("kumi_outbox", "claimed_by", "TEXT"),
    ("kumi_outbox", "retry_ms", "BIGINT"),
    ("kumi_outbox", "html_body", "TEXT"),
    ("kumi_outbox", "reply_to", "TEXT"),
    ("kumi_outbox", "list_unsubscribe", "TEXT"),
    ("kumi_outbox", "from_addr", "TEXT"),
    ("kumi_outbox", "tags", "TEXT"),
    ("kumi_outbox", "idem_key", "TEXT"),
    ("kumi_outbox", "provider_id", "TEXT"),
    ("kumi_schedules", "paused", "BIGINT"),
    ("kumi_http", "own_headers", "TEXT"),
];

/// The tables `TABLES` creates.
const NAMES: &[&str] =
    &["kumi_meta", "kumi_outbox", "kumi_jobs", "kumi_schedules", "kumi_calls", "kumi_http", "kumi_session_ends", "kumi_files", "kumi_ratelimits"];

/// What `install` would add to a database that holds `have` (each table with its columns):
/// system tables and columns of system tables that are not there yet. Empty when it would
/// change nothing.
pub fn missing(have: &std::collections::BTreeMap<String, Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = NAMES.iter().filter(|t| !have.contains_key(**t)).map(|t| format!("table {t}")).collect();
    for (table, column, _) in ADDED {
        if have.get(*table).is_some_and(|cols| !cols.iter().any(|c| c == column)) {
            out.push(format!("column {table}.{column}"));
        }
    }
    out
}

fn in_dialect(sql: &str, d: Dialect) -> String {
    sql.replace(
        "{id}",
        match d {
            Dialect::Sqlite => "INTEGER PRIMARY KEY",
            Dialect::Postgres => "BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY",
        },
    )
}

/// A stable fingerprint of the runtime's system tables, added columns and indexes.
/// Stored in `kumi_meta` under `'sysschema'` once installed so warm restarts skip
/// scanning `sqlite_master` and `pragma_table_info`.
pub fn stamp() -> String {
    let mut h = crate::sha::Sha256::new();
    h.update(TABLES.as_bytes());
    h.update(LATER_INDEXES.as_bytes());
    for (t, c, ty) in ADDED {
        h.update(t.as_bytes());
        h.update(b".");
        h.update(c.as_bytes());
        h.update(b":");
        h.update(ty.as_bytes());
        h.update(b"\n");
    }
    crate::sha::hex(&h.finish())
}

/// The system tables as an empty database gets them.
pub fn system_schema(d: Dialect) -> String {
    format!("{}{LATER_INDEXES}", in_dialect(TABLES, d))
}

/// Create the system tables in a database that may already hold them in an earlier form:
/// missing tables are created, missing columns are added, nothing else is touched. Safe to
/// repeat. Call it outside a transaction.
pub fn install(c: &mut dyn Conn, d: Dialect) -> Result<(), DbError> {
    c.batch(&in_dialect(TABLES, d))?;
    for (table, column, ty) in ADDED {
        match d {
            Dialect::Postgres => c.batch(&format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS {column} {ty}"))?,
            Dialect::Sqlite => {
                // SQLite has no `IF NOT EXISTS` for a column: ask, then add.
                let has =
                    |c: &mut dyn Conn| c.query(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = '{column}'"), &[]).map(|r| !r.is_empty());
                if !has(c)?
                    && let Err(e) = c.batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ty}"))
                {
                    // Another process starting at the same moment added it first.
                    if !has(c)? {
                        return Err(e);
                    }
                }
            }
        }
    }
    c.batch(LATER_INDEXES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Val;
    use crate::sqlite::Sqlite;

    #[test]
    fn a_database_of_the_first_release_gets_the_claim_columns() {
        let mut c = Sqlite::memory();
        // The job queue and the outbox as the first release created them.
        c.batch(
            "CREATE TABLE kumi_outbox (id INTEGER PRIMARY KEY, to_addr TEXT NOT NULL, subject TEXT NOT NULL, body TEXT NOT NULL,
               created_ms BIGINT NOT NULL, sent_ms BIGINT, attempts INTEGER NOT NULL DEFAULT 0, error TEXT);
             CREATE TABLE kumi_jobs (id INTEGER PRIMARY KEY, script TEXT NOT NULL, payload TEXT NOT NULL, run_at_ms BIGINT NOT NULL,
               attempts INTEGER NOT NULL DEFAULT 0, done_ms BIGINT, error TEXT);
             INSERT INTO kumi_jobs (script, payload, run_at_ms) VALUES ('a/b', '{}', 5);",
        )
        .unwrap();
        install(&mut c, Dialect::Sqlite).unwrap();
        // Twice changes nothing and fails nothing.
        install(&mut c, Dialect::Sqlite).unwrap();
        let rows = c.query("SELECT script, claimed_ms, claimed_by FROM kumi_jobs", &[]).unwrap();
        assert_eq!(rows, vec![vec![Val::Text("a/b".into()), Val::Null, Val::Null]]);
        c.query("SELECT claimed_ms, claimed_by, retry_ms FROM kumi_outbox", &[]).unwrap();
        // A new database has the same columns from the start.
        let mut fresh = Sqlite::memory();
        fresh.batch(&system_schema(Dialect::Sqlite)).unwrap();
        let cols = |c: &mut Sqlite, t: &str| c.query(&format!("SELECT name FROM pragma_table_info('{t}') ORDER BY name"), &[]).unwrap();
        for t in ["kumi_jobs", "kumi_outbox"] {
            assert_eq!(cols(&mut c, t), cols(&mut fresh, t), "{t}");
        }
    }
}
