//! The call log: one record per script call (HTTP calls and job runs), for the dashboard and
//! later for replay.
//!
//! Off unless `KUMI_CALL_LOG=1`. When off, `record` is one atomic read. When on, a call is
//! pushed onto a list in memory and the worker writes the list to `kumi_calls` in one
//! transaction, a second after the first call arrived or as soon as `FLUSH_ROWS` are waiting.
//! So a request never waits for the log, and a read-only request stays read-only. The table is
//! held to `KUMI_CALL_LOG_ROWS` rows (default 100,000): each write deletes the oldest beyond
//! that. Calls still in memory when the process stops are lost.
//!
//! A release carries this code when `kumi.toml` says `[ops] call_log = true` (or asks for the
//! dashboard, which shows it): the server reaches all of it through one `Code`, which such a
//! release names in its `main` and every other leaves out.
use crate::db::{Conn, DbError, Val};
use crate::http::{Req, Resp};
use crate::run::Actor;
use crate::server::{Route, Shared};
use std::borrow::Cow;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub struct Call {
    /// `shard/name`.
    pub script: &'static str,
    /// `"http"` or `"job"`.
    pub kind: &'static str,
    pub actor_id: Option<i64>,
    /// The HTTP status, or 200/500 for a job.
    pub status: u16,
    /// The error code when the script returned an error; `"panic"` when it panicked.
    pub error: Option<&'static str>,
    /// How long the call took, in microseconds.
    pub micros: i64,
    pub at_ms: i64,
    /// The call's seed, and its input as `replay::record_of` wrote it, when it is recorded.
    pub seed: Option<i64>,
    pub input: Option<String>,
}

/// The default for `KUMI_CALL_LOG_ROWS`.
pub const DEFAULT_MAX_ROWS: i64 = 100_000;
/// How long a call may wait in memory before it is written.
const FLUSH_EVERY: Duration = Duration::from_secs(1);
/// This many waiting calls are written at once, without waiting for `FLUSH_EVERY`.
const FLUSH_ROWS: usize = 500;
/// When the database cannot be written, at most this many calls wait; newer ones are dropped.
const MAX_WAITING: usize = 20_000;
/// After a failed write, try again this much later.
const RETRY_AFTER: Duration = Duration::from_secs(5);
/// Rows per multi-row INSERT.
const CHUNK: usize = 50;

/// One call as it waits in memory.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub at_ms: i64,
    pub kind: &'static str,
    pub script: Cow<'static, str>,
    pub actor_id: Option<i64>,
    pub status: u16,
    pub error: Option<Cow<'static, str>>,
    pub micros: i64,
    /// The call's seed and its recorded input, when the server records them (`replay`).
    pub seed: Option<i64>,
    pub input: Option<String>,
}

#[derive(Default)]
struct Waiting {
    entries: Vec<Entry>,
    /// When the oldest waiting entry arrived.
    first: Option<Instant>,
    /// Set after a failed write: do not try again before this.
    retry_at: Option<Instant>,
    dropped: u64,
}

type RecordJob = fn(&Recorder, Cow<'static, str>, Option<String>, i64, i64, Option<(u64, i64, &str)>);

/// The code of the call log and of recording input (`replay`), as the server calls it.
pub struct Code {
    /// Read the settings: the log, when it is switched on.
    open: fn() -> Option<Recorder>,
    record: fn(&Recorder, &Shared, Call),
    ran: fn(&Recorder, &Shared, Call, &Ran) -> Option<i64>,
    record_job: RecordJob,
    flush: fn(&Recorder, &mut dyn Conn) -> Result<usize, DbError>,
    due_in: fn(&Recorder) -> Option<Duration>,
    name_the_call: fn(&mut Resp, i64),
    /// What the server says of recording when it starts, once the settings can be read.
    start_line: fn() -> Result<String, String>,
}

/// All of it. Named by a build that has the call log, and by nothing else.
pub static CODE: Code = Code {
    open: Recorder::from_env,
    record: Recorder::record,
    ran: Recorder::ran,
    record_job: Recorder::record_job,
    flush: Recorder::flush_due,
    due_in: Recorder::due,
    name_the_call: crate::replay::name_the_call,
    start_line: || crate::replay::check_settings().map(crate::replay::start_line),
};

/// What a script's call that ran was given and what it answered, for its record.
pub struct Ran<'a> {
    pub route: &'a Route,
    pub req: &'a Req,
    pub actor: Option<&'a Actor>,
    pub answer: &'a [u8],
}

/// The call log when it is switched on: the calls waiting to be written, and the row cap.
pub struct Recorder {
    code: &'static Code,
    max_rows: i64,
    waiting: Mutex<Waiting>,
    /// Every call gets a row (`KUMI_CALL_LOG=1`). Without it the log is on only because
    /// input is recorded (`KUMI_RECORD`), and holds the calls whose input was.
    every_call: bool,
}

impl Recorder {
    pub fn new(max_rows: i64) -> Recorder {
        Recorder { code: &CODE, max_rows: max_rows.max(1), waiting: Mutex::default(), every_call: true }
    }

    fn from_env() -> Option<Recorder> {
        let every_call = std::env::var("KUMI_CALL_LOG").is_ok_and(|v| v == "1");
        // Recording a call's input needs the log to write it to.
        if !every_call && crate::replay::limits().mode == crate::replay::Mode::Off {
            return None;
        }
        let rows = std::env::var("KUMI_CALL_LOG_ROWS").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_MAX_ROWS);
        Some(Recorder { every_call, ..Recorder::new(rows) })
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Add a call. True when the worker should be woken: this is the first call waiting, or
    /// enough are waiting to write now.
    pub fn push(&self, e: Entry) -> bool {
        let mut w = self.waiting();
        if w.entries.len() >= MAX_WAITING {
            w.dropped += 1;
            return false;
        }
        w.entries.push(e);
        if w.entries.len() == 1 {
            w.first = Some(Instant::now());
            return true;
        }
        w.entries.len() == FLUSH_ROWS
    }

    /// How long until waiting calls should be written. `None` when nothing waits.
    pub fn due_in(&self) -> Option<Duration> {
        (self.code.due_in)(self)
    }

    /// Write the waiting calls if it is time. On a database error they wait for another try.
    pub fn flush(&self, conn: &mut dyn Conn) -> Result<usize, DbError> {
        (self.code.flush)(self, conn)
    }

    fn due(&self) -> Option<Duration> {
        let w = self.waiting();
        let first = w.first?;
        let now = Instant::now();
        if let Some(retry) = w.retry_at {
            return Some(retry.saturating_duration_since(now));
        }
        if w.entries.len() >= FLUSH_ROWS {
            return Some(Duration::ZERO);
        }
        Some((first + FLUSH_EVERY).saturating_duration_since(now))
    }

    fn flush_due(&self, conn: &mut dyn Conn) -> Result<usize, DbError> {
        if self.due_in() != Some(Duration::ZERO) {
            return Ok(0);
        }
        let (batch, dropped) = {
            let mut w = self.waiting();
            w.first = None;
            w.retry_at = None;
            (std::mem::take(&mut w.entries), std::mem::take(&mut w.dropped))
        };
        if dropped > 0 {
            crate::log::warn("calls", &format!("the call log could not keep up: {dropped} calls were not recorded"));
        }
        match write(conn, &batch, self.max_rows) {
            Ok(()) => Ok(batch.len()),
            Err(e) => {
                let mut w = self.waiting();
                let newer = std::mem::replace(&mut w.entries, batch);
                w.entries.extend(newer);
                w.first = Some(Instant::now());
                w.retry_at = Some(Instant::now() + RETRY_AFTER);
                Err(e)
            }
        }
    }
}

/// Called after an HTTP script call that is not recorded, off the script's transaction. Must
/// be cheap.
pub fn record(s: &Shared, call: Call) {
    if let Some(log) = recorder() {
        (log.code.record)(log, s, call);
    }
}

static RECORDER: OnceLock<Option<Recorder>> = OnceLock::new();

/// The process's recorder, when `KUMI_CALL_LOG=1`. The environment is read once.
pub fn recorder() -> Option<&'static Recorder> {
    RECORDER.get_or_init(|| crate::server::call_log().and_then(|code| (code.open)())).as_ref()
}

/// Whether calls are being recorded.
pub fn enabled() -> bool {
    recorder().is_some()
}

/// Called when a server starts: `Err` for a setting that cannot be read. A release built
/// without the call log says so to whoever switched it on.
#[cold]
#[inline(never)]
pub(crate) fn check_settings() -> Result<(), String> {
    if let Some(code) = crate::server::call_log() {
        return (code.start_line)().map(drop);
    }
    for (name, off) in [("KUMI_CALL_LOG", "0"), ("KUMI_RECORD", "off")] {
        if std::env::var(name).is_ok_and(|v| !matches!(v.trim(), "") && v.trim() != off) {
            crate::log::warn(
                "calls",
                &format!(
                    "{name} is set, but this release was built without the call log, so no call is recorded. Add `call_log = true` under `[ops]` in kumi.toml and build it again"
                ),
            );
        }
    }
    Ok(())
}

/// What a server says of recording when it starts, for whoever reads its first lines.
pub(crate) fn start_line() -> String {
    crate::server::call_log()
        .and_then(|code| (code.start_line)().ok())
        .unwrap_or_else(|| "recording: off (this release was built without it; `[ops] call_log = true` in kumi.toml)".to_string())
}

/// Called after a script's call that ran, with what its record needs. Returns the call's id
/// in the log when the caller is to be told it: in development mode, for a call that ended
/// in an internal error and was recorded.
pub fn ran(s: &Shared, call: Call, of: &Ran) -> Option<i64> {
    let log = recorder()?;
    (log.code.ran)(log, s, call, of)
}

/// Say in an error answer which call it was (`replay::name_the_call`).
pub fn name_the_call(resp: &mut Resp, id: i64) {
    if let Some(log) = recorder() {
        (log.code.name_the_call)(resp, id);
    }
}

/// Lightweight call-log flusher used by apps that have no jobs, mail, or outbound HTTP
/// (`CAP_WORKER == 0`), so the full job/SMTP/schedule worker is left out of their release.
#[cold]
#[inline(never)]
pub fn run_flusher(s: &Shared) {
    let Some(log) = recorder() else { return };
    loop {
        let wait = log.due_in();
        if wait != Some(Duration::ZERO) {
            s.wait_wake(wait);
        } else if let Ok(mut c) = s.take() {
            if let Err(e) = log.flush(&mut *c) {
                could_not_write(&e);
            }
            s.put(c);
        }
    }
}

#[cold]
#[inline(never)]
fn could_not_write(e: &DbError) {
    crate::log::error("calls", &format!("the call log could not be written, trying again shortly: {e}"));
}

/// Called by the worker after every job run. `error` is the error code of a failed run.
///
/// `run` is what the run was given, when it is known: its seed, the id of its row in the
/// queue and its payload. With it, and where the server records input (`replay`), the run
/// is recorded as a call is, so that it can be run again.
pub fn record_job(script: Cow<'static, str>, error: Option<String>, micros: i64, at_ms: i64, run: Option<(u64, i64, &str)>) {
    if let Some(log) = recorder() {
        (log.code.record_job)(log, script, error, micros, at_ms, run);
    }
}

impl Entry {
    fn of(call: &Call, seed: Option<i64>, input: Option<String>) -> Entry {
        Entry {
            at_ms: call.at_ms,
            kind: call.kind,
            script: Cow::Borrowed(call.script),
            actor_id: call.actor_id,
            status: call.status,
            error: call.error.map(Cow::Borrowed),
            micros: call.micros,
            seed,
            input,
        }
    }
}

impl Recorder {
    fn record(&self, s: &Shared, mut call: Call) {
        if !self.every_call && call.input.is_none() {
            return;
        }
        let input = call.input.take();
        if self.push(Entry::of(&call, call.seed.filter(|_| input.is_some()), input)) {
            s.wake_worker();
        }
    }

    fn ran(&self, s: &Shared, mut call: Call, of: &Ran) -> Option<i64> {
        let recording = crate::replay::limits();
        call.input = crate::replay::wanted(recording.mode, of.route.script, call.error)
            .then(|| crate::replay::record_of(of.route, of.req, of.actor, of.answer, recording.max_bytes));
        // Written at once, so that the answer can name it: a failed call is then one line
        // from being run again. Everything else is written by the worker, off this thread.
        if s.cfg.dev
            && call.input.is_some()
            && matches!(call.error, Some("internal" | "panic"))
            && let Some(id) = self.record_now(s, &call)
        {
            crate::log::script_error("script", of.route.script, &format!("recorded as call {id}; run it again with: kumi replay {id}"));
            return Some(id);
        }
        self.record(s, call);
        None
    }

    /// Write one call now, on a connection of its own, and return its id. For a call whose
    /// caller is told the id at once (a failed call in development mode, with the command that
    /// runs it again): everything else waits for the worker (`record`). `None` when the row
    /// could not be written; the call is then logged the ordinary way.
    fn record_now(&self, s: &Shared, call: &Call) -> Option<i64> {
        let mut conn = s.take().ok()?;
        // The calls that wait are older: they go first, so that ids follow the order of calls.
        let waiting = {
            let mut w = self.waiting();
            w.first = None;
            std::mem::take(&mut w.entries)
        };
        if let Err(e) = write(&mut *conn, &waiting, self.max_rows) {
            could_not_write(&e);
            let mut w = self.waiting();
            let newer = std::mem::replace(&mut w.entries, waiting);
            w.entries.extend(newer);
            w.first = Some(Instant::now());
            drop(w);
            s.put(conn);
            return None;
        }
        let returning = if s.backend.dialect() == crate::db::Dialect::Postgres { " RETURNING id" } else { "" };
        let mut args = Vec::with_capacity(COLS);
        args_into(&Entry::of(call, call.seed, call.input.clone()), &mut args);
        let id = conn.insert(&format!("{}{returning}", insert_sql(1)), &args).ok();
        s.put(conn);
        id
    }

    fn record_job(&self, script: Cow<'static, str>, error: Option<String>, micros: i64, at_ms: i64, run: Option<(u64, i64, &str)>) {
        let recording = crate::replay::limits();
        let recorded = run
            .filter(|_| crate::replay::wanted_job(recording.mode, &script, error.is_some()))
            .map(|(seed, id, payload)| (seed as i64, crate::replay::record_of_job(id, payload, recording.max_bytes)));
        // The worker itself writes the log, so nobody needs waking.
        if !self.every_call && recorded.is_none() {
            return;
        }
        let (seed, input) = recorded.map_or((None, None), |(seed, input)| (Some(seed), Some(input)));
        self.push(Entry {
            at_ms,
            kind: "job",
            script,
            actor_id: None,
            status: if error.is_none() { 200 } else { 500 },
            error: error.map(Cow::Owned),
            micros,
            seed,
            input,
        });
    }
}

const COLS: usize = 9;

fn insert_sql(rows: usize) -> String {
    let mut sql = String::from("INSERT INTO kumi_calls (at_ms, kind, script, actor_id, status, error, micros, seed, input) VALUES ");
    for r in 0..rows {
        sql.push_str(if r == 0 { "(" } else { ", (" });
        for c in 0..COLS {
            if c > 0 {
                sql.push_str(", ");
            }
            sql.push_str(&format!("?{}", r * COLS + c + 1));
        }
        sql.push(')');
    }
    sql
}

fn args_into(e: &Entry, out: &mut Vec<Val>) {
    out.push(Val::Int(e.at_ms));
    out.push(Val::Text(e.kind.to_string()));
    out.push(Val::Text(e.script.to_string()));
    out.push(e.actor_id.into());
    out.push(Val::Int(e.status as i64));
    out.push(e.error.as_ref().map(|c| c.to_string()).into());
    out.push(Val::Int(e.micros));
    out.push(e.seed.into());
    out.push(e.input.clone().into());
}

/// Store calls in one transaction and delete the oldest rows beyond `max_rows`.
///
/// On PostgreSQL this is a serializable transaction, and when two server processes write
/// their batches at the same moment the database stops one of them (see `postgres::retryable`).
/// Nothing was stored then, so the batch is simply written again.
#[cold]
#[inline(never)]
pub fn write(conn: &mut dyn Conn, entries: &[Entry], max_rows: i64) -> Result<(), DbError> {
    if entries.is_empty() {
        return Ok(());
    }
    let mut attempt = 0;
    loop {
        match write_once(conn, entries, max_rows) {
            Err(e) if crate::run::retry(&e, &mut attempt) => {}
            done => return done,
        }
    }
}

fn write_once(conn: &mut dyn Conn, entries: &[Entry], max_rows: i64) -> Result<(), DbError> {
    static MANY: OnceLock<String> = OnceLock::new();
    static ONE: OnceLock<String> = OnceLock::new();
    conn.begin(true)?;
    let done = (|| -> Result<(), DbError> {
        let mut args = Vec::with_capacity(CHUNK * COLS);
        for chunk in entries.chunks(CHUNK) {
            if chunk.len() == CHUNK {
                args.clear();
                chunk.iter().for_each(|e| args_into(e, &mut args));
                conn.exec(MANY.get_or_init(|| insert_sql(CHUNK)), &args)?;
            } else {
                for e in chunk {
                    args.clear();
                    args_into(e, &mut args);
                    conn.exec(ONE.get_or_init(|| insert_sql(1)), &args)?;
                }
            }
        }
        // Ids only grow, so everything at or below the newest id minus the cap is beyond it.
        let newest = conn.query("SELECT MAX(id) FROM kumi_calls", &[])?;
        if let Some(Val::Int(newest)) = newest.first().and_then(|r| r.first()) {
            conn.exec("DELETE FROM kumi_calls WHERE id <= ?1", &[Val::Int(newest - max_rows)])?;
        }
        conn.commit()
    })();
    if done.is_err() {
        // Also after a commit that failed: the connection must not go back inside a transaction.
        let _ = conn.rollback();
    }
    done
}

/// One recorded call, as the dashboard reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct CallRow {
    pub id: i64,
    pub at_ms: i64,
    /// `"http"` or `"job"`.
    pub kind: String,
    pub script: String,
    pub actor_id: Option<i64>,
    pub status: u16,
    pub error: Option<String>,
    pub micros: i64,
    /// Its input was recorded (`KUMI_RECORD`): the dashboard shows it and can run it again.
    pub recorded: bool,
}

/// Which calls `recent` returns. The default is the newest 100 of everything.
#[derive(Debug, Clone, Default)]
pub struct Filter<'a> {
    pub script: Option<&'a str>,
    /// `"http"` or `"job"`.
    pub kind: Option<&'a str>,
    /// Only calls that ended in an error (a declared error, a built-in one, or a panic).
    pub errors_only: bool,
    /// Only calls at or after this time.
    pub since_ms: Option<i64>,
    /// Only calls with a smaller id: pass the last id of one page to get the next.
    pub before_id: Option<i64>,
    /// At most this many; 0 means 100, and 1,000 is the most.
    pub limit: usize,
}

fn int(v: &Val) -> Result<i64, DbError> {
    match v {
        Val::Int(n) => Ok(*n),
        other => Err(DbError(format!("call log: expected a number, got {other:?}"))),
    }
}

fn text(v: &Val) -> Result<String, DbError> {
    match v {
        Val::Text(s) => Ok(s.clone()),
        other => Err(DbError(format!("call log: expected text, got {other:?}"))),
    }
}

/// Recorded calls, newest first.
#[cold]
#[inline(never)]
pub fn recent(conn: &mut dyn Conn, f: &Filter) -> Result<Vec<CallRow>, DbError> {
    let mut sql = String::from("SELECT id, at_ms, kind, script, actor_id, status, error, micros, CASE WHEN input IS NULL THEN 0 ELSE 1 END FROM kumi_calls");
    let mut args: Vec<Val> = Vec::new();
    let mut and = |sql: &mut String, cond: &str, v: Option<Val>| {
        sql.push_str(if sql.contains(" WHERE ") { " AND " } else { " WHERE " });
        match v {
            Some(v) => {
                args.push(v);
                sql.push_str(&cond.replace('?', &format!("?{}", args.len())));
            }
            None => sql.push_str(cond),
        }
    };
    if let Some(s) = f.script {
        and(&mut sql, "script = ?", Some(s.into()));
    }
    if let Some(k) = f.kind {
        and(&mut sql, "kind = ?", Some(k.into()));
    }
    if f.errors_only {
        and(&mut sql, "error IS NOT NULL", None);
    }
    if let Some(t) = f.since_ms {
        and(&mut sql, "at_ms >= ?", Some(Val::Int(t)));
    }
    if let Some(id) = f.before_id {
        and(&mut sql, "id < ?", Some(Val::Int(id)));
    }
    let limit = if f.limit == 0 { 100 } else { f.limit.min(1000) };
    sql.push_str(&format!(" ORDER BY id DESC LIMIT {limit}"));
    let mut out = Vec::new();
    for r in conn.query(&sql, &args)? {
        let [id, at_ms, kind, script, actor_id, status, error, micros, recorded] = r.as_slice() else {
            return Err(DbError("call log: a row has the wrong number of columns".into()));
        };
        out.push(CallRow {
            id: int(id)?,
            at_ms: int(at_ms)?,
            kind: text(kind)?,
            script: text(script)?,
            actor_id: if *actor_id == Val::Null { None } else { Some(int(actor_id)?) },
            status: int(status)? as u16,
            error: if *error == Val::Null { None } else { Some(text(error)?) },
            micros: int(micros)?,
            recorded: int(recorded)? != 0,
        });
    }
    Ok(out)
}

/// What one script did over a stretch of time.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptStats {
    pub script: String,
    /// `"http"` or `"job"`.
    pub kind: String,
    pub count: i64,
    /// Calls that ended in any error.
    pub errors: i64,
    /// Of those, the ones that were the server's fault: status 500 and up (panics, database errors, failed jobs).
    pub failures: i64,
    /// The median duration in microseconds.
    pub p50_micros: i64,
    /// The duration 95% of calls stayed at or under, in microseconds.
    pub p95_micros: i64,
    pub max_micros: i64,
    /// When the script was last called within the window.
    pub last_ms: i64,
}

/// The value at quantile `q` of an ascending list, by nearest rank: the smallest value that
/// at least `q` of the list is at or under.
fn quantile(sorted: &[i64], q_percent: usize) -> i64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[(sorted.len() * q_percent).div_ceil(100).max(1) - 1]
}

/// Per-script statistics for calls with `since_ms <= at_ms < until_ms`, ordered by script.
#[cold]
#[inline(never)]
pub fn stats(conn: &mut dyn Conn, since_ms: i64, until_ms: i64) -> Result<Vec<ScriptStats>, DbError> {
    let rows = conn.query(
        "SELECT script, kind, micros, status, CASE WHEN error IS NULL THEN 0 ELSE 1 END, at_ms FROM kumi_calls WHERE at_ms >= ?1 AND at_ms < ?2 ORDER BY script, kind, micros",
        &[Val::Int(since_ms), Val::Int(until_ms)],
    )?;
    let mut out: Vec<ScriptStats> = Vec::new();
    let mut durations: Vec<i64> = Vec::new();
    let close = |out: &mut Vec<ScriptStats>, durations: &mut Vec<i64>| {
        if let Some(st) = out.last_mut() {
            st.p50_micros = quantile(durations, 50);
            st.p95_micros = quantile(durations, 95);
        }
        durations.clear();
    };
    for r in &rows {
        let [Val::Text(script), Val::Text(kind), Val::Int(micros), Val::Int(status), Val::Int(error), Val::Int(at_ms)] = r.as_slice() else {
            return Err(DbError(format!("call log: unexpected row {r:?}")));
        };
        if !out.last().is_some_and(|st| st.script == *script && st.kind == *kind) {
            close(&mut out, &mut durations);
            out.push(ScriptStats {
                script: script.clone(),
                kind: kind.clone(),
                count: 0,
                errors: 0,
                failures: 0,
                p50_micros: 0,
                p95_micros: 0,
                max_micros: 0,
                last_ms: 0,
            });
        }
        let Some(st) = out.last_mut() else { continue };
        st.count += 1;
        st.errors += *error;
        st.failures += (*status >= 500) as i64;
        st.max_micros = st.max_micros.max(*micros);
        st.last_ms = st.last_ms.max(*at_ms);
        durations.push(*micros);
    }
    close(&mut out, &mut durations);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Dialect;
    use crate::sqlite::Sqlite;

    fn db() -> Sqlite {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(Dialect::Sqlite)).unwrap();
        c
    }

    fn call(script: &'static str, at_ms: i64, micros: i64, status: u16, error: Option<&'static str>) -> Entry {
        Entry {
            at_ms,
            kind: if script.starts_with("billing/") { "job" } else { "http" },
            script: Cow::Borrowed(script),
            actor_id: if status == 401 { None } else { Some(7) },
            status,
            error: error.map(Cow::Borrowed),
            micros,
            seed: None,
            input: None,
        }
    }

    fn count(c: &mut Sqlite) -> i64 {
        int(&c.query("SELECT COUNT(*) FROM kumi_calls", &[]).unwrap()[0][0]).unwrap()
    }

    #[test]
    fn calls_are_read_back_newest_first_with_filters() {
        let mut c = db();
        let entries = vec![
            call("notes/add", 1000, 300, 200, None),
            call("notes/add", 2000, 500, 409, Some("too_many")),
            call("notes/list", 3000, 100, 401, Some("unauthorized")),
            call("billing/sweep", 4000, 900, 500, Some("internal")),
            call("notes/add", 5000, 200, 200, None),
        ];
        write(&mut c, &entries, 100).unwrap();
        let all = recent(&mut c, &Filter::default()).unwrap();
        assert_eq!(all.iter().map(|r| r.at_ms).collect::<Vec<_>>(), [5000, 4000, 3000, 2000, 1000]);
        assert_eq!(
            all[3],
            CallRow {
                id: 2,
                at_ms: 2000,
                kind: "http".into(),
                script: "notes/add".into(),
                actor_id: Some(7),
                status: 409,
                error: Some("too_many".into()),
                micros: 500,
                recorded: false
            }
        );
        assert_eq!((all[2].actor_id, all[1].kind.as_str()), (None, "job"));
        let mut ids = |f: Filter| recent(&mut c, &f).unwrap().iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(Filter { script: Some("notes/add"), ..Filter::default() }), [5, 2, 1]);
        assert_eq!(ids(Filter { errors_only: true, ..Filter::default() }), [4, 3, 2]);
        assert_eq!(ids(Filter { since_ms: Some(3000), ..Filter::default() }), [5, 4, 3]);
        assert_eq!(ids(Filter { kind: Some("job"), ..Filter::default() }), [4]);
        assert_eq!(ids(Filter { limit: 2, ..Filter::default() }), [5, 4]);
        assert_eq!(ids(Filter { limit: 2, before_id: Some(4), ..Filter::default() }), [3, 2]);
        assert_eq!(ids(Filter { script: Some("notes/add"), errors_only: true, since_ms: Some(1500), before_id: Some(5), limit: 10, kind: Some("http") }), [2]);
    }

    #[test]
    fn statistics_for_a_known_set_of_calls() {
        let mut c = db();
        // notes/add: durations 1..=100 ms in a scrambled order; every tenth call returns an
        // error, and two of those are failures.
        let mut entries = Vec::new();
        for i in 0..100i64 {
            let ms = (i * 37) % 100 + 1;
            let (status, error) = match ms {
                50 | 100 => (500, Some("panic")),
                _ if ms % 10 == 0 => (409, Some("too_many")),
                _ => (200, None),
            };
            entries.push(call("notes/add", 10_000 + i, ms * 1000, status, error));
        }
        entries.push(call("notes/list", 10_050, 700, 200, None));
        entries.push(call("billing/sweep", 10_060, 40, 200, None));
        entries.push(call("billing/sweep", 10_070, 60, 500, Some("internal")));
        entries.push(call("billing/sweep", 10_080, 50, 200, None));
        // Outside the window on both sides.
        entries.push(call("notes/list", 9_999, 1, 200, None));
        entries.push(call("notes/list", 20_000, 1, 500, Some("panic")));
        write(&mut c, &entries, 1000).unwrap();
        let st = stats(&mut c, 10_000, 20_000).unwrap();
        assert_eq!(st.iter().map(|s| s.script.as_str()).collect::<Vec<_>>(), ["billing/sweep", "notes/add", "notes/list"]);
        assert_eq!(
            st[0],
            ScriptStats {
                script: "billing/sweep".into(),
                kind: "job".into(),
                count: 3,
                errors: 1,
                failures: 1,
                p50_micros: 50,
                p95_micros: 60,
                max_micros: 60,
                last_ms: 10_080
            }
        );
        assert_eq!(
            st[1],
            ScriptStats {
                script: "notes/add".into(),
                kind: "http".into(),
                count: 100,
                errors: 10,
                failures: 2,
                p50_micros: 50_000,
                p95_micros: 95_000,
                max_micros: 100_000,
                last_ms: 10_099
            }
        );
        assert_eq!((st[2].count, st[2].errors, st[2].p50_micros, st[2].p95_micros), (1, 0, 700, 700));
        assert!(stats(&mut c, 30_000, 40_000).unwrap().is_empty());
    }

    #[test]
    fn quantiles_use_the_nearest_rank() {
        assert_eq!(quantile(&[], 50), 0);
        assert_eq!((quantile(&[7], 50), quantile(&[7], 95)), (7, 7));
        assert_eq!((quantile(&[1, 2], 50), quantile(&[1, 2], 95)), (1, 2));
        assert_eq!((quantile(&[1, 2, 3], 50), quantile(&[1, 2, 3], 95)), (2, 3));
        let v: Vec<i64> = (1..=20).collect();
        assert_eq!((quantile(&v, 50), quantile(&v, 95)), (10, 19));
    }

    #[test]
    fn the_table_is_held_to_its_row_cap() {
        let mut c = db();
        let batch = |from: i64, n: i64| (from..from + n).map(|i| call("notes/add", i, 10, 200, None)).collect::<Vec<_>>();
        // More than one multi-row statement plus a remainder.
        write(&mut c, &batch(0, 2 * CHUNK as i64 + 7), 1000).unwrap();
        assert_eq!(count(&mut c), 2 * CHUNK as i64 + 7);
        write(&mut c, &batch(1000, 30), 40).unwrap();
        assert_eq!(count(&mut c), 40);
        write(&mut c, &batch(2000, 500), 40).unwrap();
        assert_eq!(count(&mut c), 40);
        // What stays is the newest.
        let kept = recent(&mut c, &Filter { limit: 1000, ..Filter::default() }).unwrap();
        assert_eq!((kept.first().unwrap().at_ms, kept.last().unwrap().at_ms), (2499, 2460));
        write(&mut c, &[], 1).unwrap();
        assert_eq!(count(&mut c), 40);
    }

    #[test]
    fn calls_wait_in_memory_until_they_are_due() {
        let mut c = db();
        let log = Recorder::new(1000);
        assert_eq!(log.due_in(), None);
        assert_eq!(log.flush(&mut c).unwrap(), 0);
        // The first call asks for the worker; the next ones do not, until a full batch waits.
        assert!(log.push(call("notes/add", 1, 10, 200, None)));
        assert!(!log.push(call("notes/add", 2, 10, 200, None)));
        let wait = log.due_in().expect("something waits");
        assert!(wait > Duration::from_millis(500) && wait <= FLUSH_EVERY, "{wait:?}");
        assert_eq!(log.flush(&mut c).unwrap(), 0);
        assert_eq!(count(&mut c), 0);
        let mut woke = 0;
        for i in 2..FLUSH_ROWS as i64 + 10 {
            woke += log.push(call("notes/add", i, 10, 200, None)) as i64;
        }
        assert_eq!(woke, 1);
        assert_eq!(log.due_in(), Some(Duration::ZERO));
        assert_eq!(log.flush(&mut c).unwrap(), FLUSH_ROWS + 10);
        assert_eq!(count(&mut c), FLUSH_ROWS as i64 + 10);
        assert_eq!(log.due_in(), None);
        // After the list emptied, the next call asks for the worker again.
        assert!(log.push(call("notes/add", 1, 10, 200, None)));
    }

    #[test]
    fn a_failed_write_keeps_the_calls_for_another_try() {
        let mut c = db();
        let log = Recorder::new(1000);
        for i in 0..FLUSH_ROWS as i64 {
            log.push(call("notes/add", i, 10, 200, None));
        }
        c.batch("ALTER TABLE kumi_calls RENAME TO gone").unwrap();
        assert!(log.flush(&mut c).is_err());
        log.push(call("notes/add", 9999, 10, 200, None));
        // Not retried at once.
        let wait = log.due_in().expect("still waiting");
        assert!(wait > Duration::from_secs(1), "{wait:?}");
        assert_eq!(log.flush(&mut c).unwrap(), 0);
        c.batch("ALTER TABLE gone RENAME TO kumi_calls").unwrap();
        log.waiting().retry_at = Some(Instant::now());
        assert_eq!(log.flush(&mut c).unwrap(), FLUSH_ROWS + 1);
        // In the order they happened.
        let kept = recent(&mut c, &Filter { limit: 1000, ..Filter::default() }).unwrap();
        assert_eq!((kept.first().unwrap().at_ms, kept.last().unwrap().at_ms), (9999, 0));
    }

    #[test]
    fn a_stuck_database_cannot_grow_the_list_without_bound() {
        let log = Recorder::new(1000);
        for i in 0..MAX_WAITING as i64 + 5 {
            log.push(call("notes/add", i, 10, 200, None));
        }
        let w = log.waiting();
        assert_eq!((w.entries.len(), w.dropped), (MAX_WAITING, 5));
    }
}
