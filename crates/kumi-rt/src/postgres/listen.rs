//! Live updates on PostgreSQL. A connection cannot see what other connections (or other server
//! processes) commit, so the database tells us: a trigger on every watched table sends one
//! notification per topic, and one listener connection hands them to the hub. PostgreSQL
//! delivers notifications when the writing transaction commits and drops them when it rolls
//! back, and it sends each distinct topic once per transaction.
use super::conn::PgConn;
use super::{Config, ident, literal};
use crate::db::{Conn, DbError, Val};
use std::collections::BTreeSet;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Serializes trigger installation between processes that start at the same moment.
const INSTALL_LOCK: i64 = 0x6572_7261_6e64_6c76;
/// How long the listener waits in silence before it asks the server for a sign of life.
const IDLE: Duration = Duration::from_secs(30);
const PATIENCE: Duration = Duration::from_secs(10);

/// The body of `kumi_notify()`. Trigger arguments: the channel, the table as the app names it,
/// then for every watched column its name as the app writes it and its real name.
/// A topic is `table`, or `table.column=value` for the old and the new value of a watched
/// column: integers and text as they are, booleans as 1 and 0 (what the app's `bool` is),
/// NULL and structured values not at all. A notification payload must stay under 8000 bytes,
/// so a value that would make a longer topic produces no key topic (the table topic still goes out).
const NOTIFY_BODY: &str = "
DECLARE
  old_row jsonb;
  new_row jsonb;
  val jsonb;
  topic text;
  i int := 2;
BEGIN
  PERFORM pg_notify(TG_ARGV[0], TG_ARGV[1]);
  IF TG_NARGS > 2 THEN
    IF TG_OP <> 'INSERT' THEN old_row := to_jsonb(OLD); END IF;
    IF TG_OP <> 'DELETE' THEN new_row := to_jsonb(NEW); END IF;
    WHILE i + 1 < TG_NARGS LOOP
      FOREACH val IN ARRAY ARRAY[old_row -> TG_ARGV[i + 1], new_row -> TG_ARGV[i + 1]] LOOP
        topic := CASE jsonb_typeof(val)
          WHEN 'number' THEN val #>> '{}'
          WHEN 'string' THEN val #>> '{}'
          WHEN 'boolean' THEN CASE WHEN val = 'true'::jsonb THEN '1' ELSE '0' END
          ELSE NULL END;
        IF topic IS NOT NULL THEN
          topic := TG_ARGV[1] || '.' || TG_ARGV[i] || '=' || topic;
          IF octet_length(topic) < 8000 THEN
            PERFORM pg_notify(TG_ARGV[0], topic);
          END IF;
        END IF;
      END LOOP;
      i := i + 2;
    END LOOP;
  END IF;
  RETURN NULL;
END
";

/// Statement-level trigger body for keyed watches on regular tables (`relkind = 'r'`).
/// Uses PostgreSQL transition tables (`old_rows`, `new_rows`) with `SELECT DISTINCT` so a
/// bulk statement touching 50,000 rows emits at most one `pg_notify` per distinct watched
/// key instead of invoking PL/pgSQL 50,000 times.
const NOTIFY_STMT_BODY: &str = "
DECLARE
  topic text;
  i int := 2;
  val_sql text := 'CASE jsonb_typeof(v) WHEN ''number'' THEN v #>> ''{}'' WHEN ''string'' THEN v #>> ''{}'' WHEN ''boolean'' THEN CASE WHEN v = ''true''::jsonb THEN ''1'' ELSE ''0'' END ELSE NULL END';
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NOT EXISTS (SELECT 1 FROM new_rows) THEN RETURN NULL; END IF;
  ELSIF TG_OP = 'DELETE' THEN
    IF NOT EXISTS (SELECT 1 FROM old_rows) THEN RETURN NULL; END IF;
  ELSE
    IF NOT EXISTS (SELECT 1 FROM old_rows) AND NOT EXISTS (SELECT 1 FROM new_rows) THEN RETURN NULL; END IF;
  END IF;
  PERFORM pg_notify(TG_ARGV[0], TG_ARGV[1]);
  WHILE i + 1 < TG_NARGS LOOP
    IF TG_OP = 'INSERT' THEN
      FOR topic IN EXECUTE format(
        'SELECT DISTINCT ' || val_sql || ' FROM (SELECT to_jsonb(r.%I) AS v FROM new_rows r) s',
        TG_ARGV[i + 1]
      ) LOOP
        IF topic IS NOT NULL AND octet_length(TG_ARGV[1] || '.' || TG_ARGV[i] || '=' || topic) < 8000 THEN
          PERFORM pg_notify(TG_ARGV[0], TG_ARGV[1] || '.' || TG_ARGV[i] || '=' || topic);
        END IF;
      END LOOP;
    ELSIF TG_OP = 'DELETE' THEN
      FOR topic IN EXECUTE format(
        'SELECT DISTINCT ' || val_sql || ' FROM (SELECT to_jsonb(r.%I) AS v FROM old_rows r) s',
        TG_ARGV[i + 1]
      ) LOOP
        IF topic IS NOT NULL AND octet_length(TG_ARGV[1] || '.' || TG_ARGV[i] || '=' || topic) < 8000 THEN
          PERFORM pg_notify(TG_ARGV[0], TG_ARGV[1] || '.' || TG_ARGV[i] || '=' || topic);
        END IF;
      END LOOP;
    ELSE
      FOR topic IN EXECUTE format(
        'SELECT DISTINCT ' || val_sql || ' FROM (SELECT to_jsonb(r.%I) AS v FROM old_rows r UNION SELECT to_jsonb(r.%I) AS v FROM new_rows r) s',
        TG_ARGV[i + 1], TG_ARGV[i + 1]
      ) LOOP
        IF topic IS NOT NULL AND octet_length(TG_ARGV[1] || '.' || TG_ARGV[i] || '=' || topic) < 8000 THEN
          PERFORM pg_notify(TG_ARGV[0], TG_ARGV[1] || '.' || TG_ARGV[i] || '=' || topic);
        END IF;
      END LOOP;
    END IF;
    i := i + 2;
  END LOOP;
  RETURN NULL;
END
";

fn text_at(row: &[Val], i: usize) -> Option<&str> {
    match row.get(i) {
        Some(Val::Text(s)) => Some(s),
        _ => None,
    }
}

fn int_at(row: &[Val], i: usize) -> Option<i64> {
    match row.get(i) {
        Some(Val::Int(n)) => Some(*n),
        _ => None,
    }
}

/// Make the triggers match `watch`: create the function and the missing triggers, replace
/// triggers whose columns changed, remove triggers from tables no page watches any more.
/// Nothing is touched when everything is already in place. Returns the channel to listen on.
pub(super) fn install(c: &mut PgConn, watch: &[(String, Vec<String>)]) -> Result<String, DbError> {
    // Read committed, not serializable: after waiting for the lock we must see what the
    // process that held it created.
    c.batch("BEGIN")?;
    match install_inside(c, watch) {
        Ok(channel) => {
            c.commit()?;
            Ok(channel)
        }
        Err(e) => {
            let _ = c.rollback();
            Err(DbError(format!("live updates need a trigger on each watched table, and setting them up failed: {}", e.0)))
        }
    }
}

fn trigger_names(runtime_schema: Option<&str>) -> (String, String, String, String) {
    match runtime_schema {
        None => ("kumi_live".into(), "kumi_live_ins".into(), "kumi_live_upd".into(), "kumi_live_del".into()),
        Some(rs) => {
            // Keep trigger names unique per runtime_schema (so multiple services sharing one DB
            // can even watch the same table) and safely <= 63 bytes for PostgreSQL identifiers.
            let base = if rs.len() <= 44 {
                format!("kumi_live_{rs}")
            } else {
                let h = crate::sha::hex(&crate::sha::sha256(rs.as_bytes()));
                format!("kumi_live_{}", &h[..16])
            };
            (base.clone(), format!("{base}_ins"), format!("{base}_upd"), format!("{base}_del"))
        }
    }
}

fn install_inside(c: &mut PgConn, watch: &[(String, Vec<String>)]) -> Result<String, DbError> {
    c.query("SELECT pg_advisory_xact_lock(?1)", &[Val::Int(INSTALL_LOCK)])?;
    let rt_schema = crate::db::db_options().runtime_schema;
    let here = c.query("SELECT current_schema()::text", &[])?;
    let Some(schema) = here.first().and_then(|r| text_at(r, 0)).map(str::to_string) else {
        return Err(DbError("the connection has no schema to work in (check search_path)".into()));
    };
    let fn_schema = rt_schema.map(str::to_string).unwrap_or_else(|| schema.clone());
    let chan_row = c.query("SELECT 'kumi_' || md5(?1::text)", &[Val::from(&fn_schema)])?;
    let Some(channel) = chan_row.first().and_then(|r| text_at(r, 0)).map(str::to_string) else {
        return Err(DbError("could not compute live notification channel".into()));
    };
    let (tg_plain, tg_ins, tg_upd, tg_del) = trigger_names(rt_schema);
    let function = format!("{}.kumi_notify", ident(&fn_schema));
    let stmt_function = format!("{}.kumi_notify_stmt", ident(&fn_schema));

    let have = c.query(
        "SELECT p.proname::text, p.prosrc FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
         WHERE p.proname IN ('kumi_notify', 'kumi_notify_stmt') AND p.pronargs = 0 AND n.nspname = ?1",
        &[Val::from(&fn_schema)],
    )?;
    let have_row_fn = have.iter().any(|r| text_at(r, 0) == Some("kumi_notify"));
    let have_stmt_fn = have.iter().any(|r| text_at(r, 0) == Some("kumi_notify_stmt"));
    let have_any_fn = have_row_fn || have_stmt_fn;
    if !watch.is_empty() {
        if have.iter().find(|r| text_at(r, 0) == Some("kumi_notify")).and_then(|r| text_at(r, 1)) != Some(NOTIFY_BODY) {
            c.batch(&format!("CREATE OR REPLACE FUNCTION {function}() RETURNS trigger LANGUAGE plpgsql AS $kumi_notify${NOTIFY_BODY}$kumi_notify$"))?;
        }
        if have.iter().find(|r| text_at(r, 0) == Some("kumi_notify_stmt")).and_then(|r| text_at(r, 1)) != Some(NOTIFY_STMT_BODY) {
            c.batch(&format!(
                "CREATE OR REPLACE FUNCTION {stmt_function}() RETURNS trigger LANGUAGE plpgsql AS $kumi_notify_stmt${NOTIFY_STMT_BODY}$kumi_notify_stmt$"
            ))?;
        }
    }

    // Existing Kumi live triggers owned by this service's `fn_schema`:
    // (table_oid, table_regclass, trigger_name, args_hex, is_row_level).
    let existing = if have_any_fn {
        c.query(
            "SELECT t.tgrelid::bigint, t.tgrelid::regclass::text, t.tgname::text, encode(t.tgargs, 'hex'), (t.tgtype & 1)::bigint \
             FROM pg_trigger t \
             JOIN pg_proc p ON p.oid = t.tgfoid JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE NOT t.tgisinternal AND p.proname IN ('kumi_notify', 'kumi_notify_stmt') AND n.nspname = ?1",
            &[Val::from(&fn_schema)],
        )?
    } else {
        Vec::new()
    };

    let mut wanted = BTreeSet::new();
    for (table, cols) in watch {
        let find = "SELECT c.oid::bigint, c.oid::regclass::text, c.relkind::text FROM pg_class c WHERE c.oid = to_regclass(?1) AND c.relkind IN ('r', 'p')";
        // The name as SQL would read it (unquoted names fold to lower case), then as written.
        let mut found = c.query(find, &[Val::from(table)])?;
        if found.is_empty() {
            found = c.query(find, &[Val::Text(ident(table))])?;
        }
        let (Some(oid), Some(sql_name), Some(relkind)) =
            (found.first().and_then(|r| int_at(r, 0)), found.first().and_then(|r| text_at(r, 1)), found.first().and_then(|r| text_at(r, 2)))
        else {
            return Err(DbError(format!("live: no table {table}")));
        };
        let sql_name = sql_name.to_string();
        let is_partitioned = relkind == "p";
        let real: Vec<String> = c
            .query("SELECT attname::text FROM pg_attribute WHERE attrelid = ?1 AND attnum > 0 AND NOT attisdropped", &[Val::Int(oid)])?
            .iter()
            .filter_map(|r| text_at(r, 0).map(str::to_string))
            .collect();
        let mut args = vec![channel.clone(), table.clone()];
        for col in cols {
            let lower = col.to_ascii_lowercase();
            let Some(real) = real.iter().find(|r| *r == col).or_else(|| real.iter().find(|r| **r == lower)) else {
                return Err(DbError(format!("live: no column {table}.{col}")));
            };
            args.push(col.clone());
            args.push(real.clone());
        }
        wanted.insert(oid);
        // `tgargs` holds each argument followed by a zero byte.
        let hex: String = args.iter().map(|a| crate::sha::hex(a.as_bytes()) + "00").collect();
        let use_stmt_transition = !cols.is_empty() && !is_partitioned;
        let use_stmt_plain = cols.is_empty();
        let cur_for_table: Vec<(&str, &str, i64)> =
            existing.iter().filter(|r| int_at(r, 0) == Some(oid)).filter_map(|r| Some((text_at(r, 2)?, text_at(r, 3)?, int_at(r, 4)?))).collect();

        let already_matches = if use_stmt_transition {
            cur_for_table.len() == 3
                && [tg_ins.as_str(), tg_upd.as_str(), tg_del.as_str()]
                    .iter()
                    .all(|&name| cur_for_table.iter().any(|(n, h, row)| *n == name && *h == hex.as_str() && *row == 0))
        } else if use_stmt_plain {
            cur_for_table.len() == 1 && cur_for_table[0] == (tg_plain.as_str(), hex.as_str(), 0)
        } else {
            // Partitioned table with keyed columns: PostgreSQL forbids transition tables on partitioned tables.
            cur_for_table.len() == 1 && cur_for_table[0] == (tg_plain.as_str(), hex.as_str(), 1)
        };
        if already_matches {
            continue;
        }
        for (tg_name, _, _) in &cur_for_table {
            c.batch(&format!("DROP TRIGGER {} ON {sql_name}", ident(tg_name)))?;
        }
        let list: Vec<String> = args.iter().map(|a| literal(a)).collect();
        let arg_sql = list.join(", ");
        if use_stmt_transition {
            c.batch(&format!(
                "CREATE TRIGGER {} AFTER INSERT ON {sql_name} REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION {stmt_function}({arg_sql}); \
                 CREATE TRIGGER {} AFTER UPDATE ON {sql_name} REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION {stmt_function}({arg_sql}); \
                 CREATE TRIGGER {} AFTER DELETE ON {sql_name} REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION {stmt_function}({arg_sql})",
                ident(&tg_ins),
                ident(&tg_upd),
                ident(&tg_del),
            ))?;
        } else if use_stmt_plain {
            c.batch(&format!(
                "CREATE TRIGGER {} AFTER INSERT OR UPDATE OR DELETE ON {sql_name} FOR EACH STATEMENT EXECUTE FUNCTION {function}({arg_sql})",
                ident(&tg_plain),
            ))?;
        } else {
            c.batch(&format!(
                "CREATE TRIGGER {} AFTER INSERT OR UPDATE OR DELETE ON {sql_name} FOR EACH ROW EXECUTE FUNCTION {function}({arg_sql})",
                ident(&tg_plain),
            ))?;
        }
    }
    for r in &existing {
        if let (Some(oid), Some(sql_name), Some(tg_name)) = (int_at(r, 0), text_at(r, 1), text_at(r, 2))
            && !wanted.contains(&oid)
        {
            c.batch(&format!("DROP TRIGGER IF EXISTS {} ON {sql_name}", ident(tg_name)))?;
        }
    }
    if watch.is_empty() {
        if have_row_fn {
            c.batch(&format!("DROP FUNCTION IF EXISTS {function}()"))?;
        }
        if have_stmt_fn {
            c.batch(&format!("DROP FUNCTION IF EXISTS {stmt_function}()"))?;
        }
    }
    Ok(channel)
}

/// Lets the backend end its listener: the flag says stop, closing the socket wakes the thread.
pub(super) struct Stop {
    flag: AtomicBool,
    sock: Mutex<Option<TcpStream>>,
}

impl Stop {
    pub(super) fn new(conn: &PgConn) -> Stop {
        Stop { flag: AtomicBool::new(false), sock: Mutex::new(conn.socket()) }
    }
    pub(super) fn stop(&self) {
        self.flag.store(true, Ordering::SeqCst);
        if let Some(s) = self.sock.lock().unwrap().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
    fn stopped(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// A connection that listens on `channel`.
pub(super) fn open(cfg: &Config, channel: &str) -> Result<PgConn, DbError> {
    let mut c = PgConn::connect(cfg)?;
    c.batch(&format!("LISTEN {}", ident(channel)))?;
    Ok(c)
}

/// The listener thread: hand every batch of topics to `publish`; when the connection drops,
/// connect again.
pub(super) fn run(mut conn: PgConn, cfg: Arc<Config>, channel: String, tables: Vec<String>, publish: Box<dyn Fn(Vec<String>) + Send + Sync>, stop: Arc<Stop>) {
    loop {
        if stop.stopped() {
            return;
        }
        let got = match conn.notifications(IDLE) {
            Ok(topics) if topics.is_empty() => conn.ping(PATIENCE),
            other => other,
        };
        match got {
            Ok(topics) => {
                if !topics.is_empty() {
                    let unique: BTreeSet<String> = topics.into_iter().collect();
                    publish(unique.into_iter().collect());
                }
            }
            Err(e) => {
                if stop.stopped() {
                    return;
                }
                crate::log::warn("live", &format!("live updates: {e}; connecting again"));
                let mut wait = Duration::from_millis(200);
                conn = loop {
                    match open(&cfg, &channel) {
                        Ok(c) => break c,
                        Err(e) => {
                            crate::log::warn("live", &format!("live updates: {e}"));
                            let mut slept = Duration::ZERO;
                            while slept < wait {
                                if stop.stopped() {
                                    return;
                                }
                                std::thread::sleep(Duration::from_millis(100));
                                slept += Duration::from_millis(100);
                            }
                            wait = (wait * 2).min(Duration::from_secs(5));
                        }
                    }
                };
                *stop.sock.lock().unwrap() = conn.socket();
                if stop.stopped() {
                    return;
                }
                crate::log::info("live", "live updates: listening again");
                // Changes committed while nobody listened are lost. Wildcard table topics refresh
                // both table-level and row-scoped live pages and invalidate cached responses.
                publish(tables.iter().map(|t| format!("{t}.*")).collect());
            }
        }
    }
}
