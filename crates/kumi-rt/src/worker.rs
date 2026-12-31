//! The background worker: delivers stored mail, queues scheduled jobs when they are due, runs
//! queued jobs and writes the call log. It sleeps until a request stores something or the next
//! thing is due. On SQLite it never polls; on PostgreSQL an idle worker also looks once a
//! minute, for work another server process stored (`LOOK_AGAIN`).
//!
//! Several server processes may share one database, so a worker never runs a job or sends a
//! message it has merely seen. It claims it first:
//!
//! - **Claim.** Set `claimed_ms` and `claimed_by` on unclaimed due rows in one transaction.
//!   PostgreSQL skips rows another worker holds locked. SQLite takes the write turn before
//!   choosing the rows, so no other writer can change the order before the update.
//! - **Fewer turns on SQLite.** There every write waits in the one line of writers, behind
//!   and in front of the requests, and a worker that writes to find out that nothing is due
//!   takes a turn for nothing. So on SQLite the worker reads first (a read waits for nobody)
//!   and writes only when there is something to claim, and it claims the oldest `JOB_BATCH`
//!   due jobs under one claim, stopping before a concurrency limit. When the oldest job
//!   has a limit, the worker takes just one eligible job. One process owns a file, so no other
//!   worker waits for the jobs a batch holds. A batch that is cut short (a run given up on,
//!   an error) gives back what it did not run, with nothing counted, at the next pass; when
//!   the process dies instead, the stale claim is released as always and the attempt is
//!   counted for the job that was running, the first of the claim still waiting, not for
//!   the ones behind it. On PostgreSQL a claim is one job, as before.
//! - **A job's run** is one transaction whose first statement takes the queue row again,
//!   under this worker's claim (`Claimed::begin`). From then until commit or rollback the
//!   row is locked by this transaction, so no other worker can take the job however long it
//!   runs, and a run that the database makes start over (see `run::retry`) starts by taking
//!   the row again: if the claim is gone, the body does not run a second time.
//!   `run::finish` marks the row done in that same transaction and fails it unless exactly
//!   one waiting row was marked.
//! - **A worker that dies** between claiming and finishing leaves its claim behind. A job's
//!   claim whose row no running transaction holds is released by whichever worker sees it
//!   next, counted as one failed attempt, so a job that kills its worker every time is given
//!   up on like any other failing job. It is released as soon as the worker is known to be
//!   gone, which is at once (`Presence`), and otherwise when it is older than `JOB_CLAIM_MS`.
//! - **Known to be gone.** A claim's age says little: the process that made it may have been
//!   killed a millisecond later, and a restart then waited fifteen seconds for a job and a
//!   minute for a message that nobody was working on. So a worker shows that it lives with
//!   something the operating system or the database takes away when its process ends, however
//!   it ends. On SQLite it is a lock on the file `<database>-lock`: one worker works a
//!   database file, so whoever holds that lock knows that every claim in the file that is
//!   not its own was left by a process that is gone, and releases them all when it gets the
//!   lock. A second server process on the same file does not get it: its worker says so and
//!   waits, and touches no claim until the first is gone. On PostgreSQL it is an advisory
//!   lock that a session of the worker's own holds, with the lock's key in the name of every
//!   claim (`p<key>-...`); a claim whose key nobody holds is a dead worker's, and every
//!   worker that looks releases it or takes it over. Where neither can be had (a file system
//!   without locks, a database that refuses one more session, a claim made by an earlier
//!   version) the age decides, as before.
//! - **A job that runs too long** (`KUMI_JOB_TIMEOUT`, 300 seconds unless set) is given up
//!   on. A job runs on a thread of its own, which cannot be stopped; so the worker and the
//!   job's connection share one word of state, and "give up" and "commit" both have to win
//!   it: a job that was given up on can no longer commit, and one whose commit has begun is
//!   no longer given up on. After that its connection refuses every statement, its session
//!   in the database is ended (PostgreSQL) or its running statement stopped (SQLite), which
//!   releases its hold on the queue row, and the run counts as a failed attempt.
//! - **Mail** is claimed the same way (on SQLite up to `MAIL_BATCH` messages under one
//!   claim, on PostgreSQL one), sent one after another, by SMTP over one connection for the
//!   whole pass, and each marked sent as soon as the server took it. A worker that dies after
//!   sending and before marking leaves a claim that is released like a job's (at once when
//!   the worker is known to be gone, after `MAIL_CLAIM_MS` otherwise); the message is then
//!   sent again. That is the one way a message goes out twice, and it is still one message:
//!   the ones a batch had not sent yet were not sent. A delivery that fails ends the pass, and so does a pass that has taken
//!   `MAIL_PASS_MS`: the messages it had not come to are given back at once, due as before.
use crate::db::{Conn, DbError, Dialect, Val};
use crate::json;
use crate::run::{Env, now_ms};
use crate::sched::{self, Schedules};
use crate::server::Shared;
use std::borrow::Cow;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

/// A job, or a message, that failed this many times is given up on.
pub const MAX_ATTEMPTS: i64 = 5;
/// How long a claim on a job stands when the worker that made it does nothing with it. A
/// live worker takes the row inside the job's transaction within a millisecond of claiming
/// it, so only the claim of a worker that died gets this old.
pub const JOB_CLAIM_MS: i64 = 15_000;
/// How long a claim on a message stands. Longer than a delivery can take (20 s).
pub const MAIL_CLAIM_MS: i64 = 60_000;
/// How many due jobs one claim takes on SQLite, where a claim is a turn in the writers' line.
pub const JOB_BATCH: usize = 128;
/// How many due messages one claim takes on SQLite.
pub const MAIL_BATCH: usize = 64;
/// A pass over claimed messages starts no delivery after this long: one delivery can take 20
/// seconds, and the claim on the ones still waiting must not run out (`MAIL_CLAIM_MS`)
/// while this worker is still going to send them.
const MAIL_PASS_MS: u64 = 20_000;
/// On PostgreSQL other server processes may share the database, and work they stored (a job
/// queued through a server that then stopped or is busy with a long job) wakes nobody here.
/// So a worker with nothing to do looks again after this long. On SQLite, where one process
/// owns the file, it sleeps until it is woken.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// The class of the advisory lock a worker's own session holds on PostgreSQL for as long as
/// its process lives (`Presence`). The lock's second key is the worker's, and is in the name
/// of every claim it makes.
pub const WORKER_LOCK: i64 = 20_261_205;
/// On PostgreSQL, how soon a worker looks again while another worker's claim stands: that
/// worker may be killed at any moment, and nothing would tell this one.
const CLAIM_LOOK_MS: i64 = 1_000;
/// After a delivery failed, no message is tried for this long: a provider that is down is
/// not asked again for every waiting message at once.
const MAIL_PAUSE_MS: i64 = 10_000;

/// Per-job retry, backoff, timeout, and concurrency policy declared by generated `main`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobPolicy {
    pub script: &'static str,
    pub max_attempts: i64,
    pub backoff_ms: i64,
    pub max_backoff_ms: i64,
    pub timeout_secs: Option<u64>,
    pub conc_limit: Option<i64>,
}

const DEFAULT_POLICY: JobPolicy =
    JobPolicy { script: "", max_attempts: MAX_ATTEMPTS, backoff_ms: 1_000, max_backoff_ms: 1_024_000, timeout_secs: None, conc_limit: None };

static JOB_POLICIES: std::sync::OnceLock<&'static [JobPolicy]> = std::sync::OnceLock::new();

/// Called by generated `main` when any job sets custom `retry`, `timeout`, or `concurrency`.
pub fn declare_job_policies(policies: &'static [JobPolicy]) {
    let _ = JOB_POLICIES.set(policies);
}

/// Look up the runtime policy for `script` (falls back to the default 5-attempt 1s..1024s policy).
pub fn policy_of(script: &str) -> JobPolicy {
    JOB_POLICIES.get().and_then(|list| list.iter().find(|p| p.script == script).copied()).unwrap_or(DEFAULT_POLICY)
}

/// Exponential backoff for failure `failed` (0-based), starting at `base_ms` and capped at `max_ms`.
pub fn backoff_for(failed: i64, base_ms: i64, max_ms: i64) -> i64 {
    let base = base_ms.max(100);
    let cap = max_ms.max(base);
    let shift = failed.clamp(0, 30) as u32;
    base.saturating_mul(1i64.checked_shl(shift).unwrap_or(i64::MAX)).min(cap)
}

/// How long after its `failed`-th failure a job is tried again: 1, 2, 4, 8 seconds.
pub fn job_backoff_ms(failed: i64) -> i64 {
    backoff_for(failed, 1_000, 1_024_000)
}

/// How long after its `failed`-th failure a message is tried again: 1, 4, 16, 64 minutes, so
/// that the five tries span an outage of over an hour.
pub fn mail_backoff_ms(failed: i64) -> i64 {
    60_000i64 << (2 * failed.clamp(0, 5))
}

/// How long a job may run before it is given up on: `KUMI_JOB_TIMEOUT` in seconds, 300
/// unless set.
pub fn job_timeout() -> Duration {
    static T: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *T.get_or_init(|| Duration::from_secs(std::env::var("KUMI_JOB_TIMEOUT").ok().and_then(|v| v.parse::<u64>().ok()).filter(|n| *n > 0).unwrap_or(300)))
}

/// How a worker shows that it lives, so that what it had claimed is not waited for when it
/// is gone (the module comment, "Known to be gone").
#[derive(Default)]
struct Presence {
    /// SQLite: the lock on `<database>-lock`, held until the process ends.
    file: Option<std::fs::File>,
    /// SQLite: the lock was just got, and what other processes left claimed is still to be released.
    sweep: bool,
    /// PostgreSQL: the session that holds the advisory lock `(WORKER_LOCK, key)`.
    session: Option<Box<dyn Conn>>,
}

/// The file beside an SQLite database whose lock says "a worker of a living process works
/// this database".
pub fn lock_file(db: &str) -> String {
    format!("{db}-lock")
}

/// Take the worker's lock of the SQLite database at `db`, waiting for as long as another
/// process holds it. `None` when the file cannot be made or locked here: then nothing is
/// known about who else is there, and claims are released by their age alone.
fn sole_worker(db: &str) -> Option<std::fs::File> {
    // A database that is no file of its own (in memory, or named by a URI) has no place beside it.
    if db.is_empty() || db.starts_with(':') || db.starts_with("file:") {
        return None;
    }
    let path = lock_file(db);
    let unknown = |what: &str, e: &dyn std::fmt::Display| {
        crate::log::warn(
            "worker",
            &format!(
                "{path} {what}: {e}. Without it this server cannot know that it is the only one working {db}: what a stopped server had taken is picked up after {} s (jobs) or {} s (mail), not at once",
                JOB_CLAIM_MS / 1000,
                MAIL_CLAIM_MS / 1000
            ),
        );
    };
    let file = match std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path) {
        Ok(file) => file,
        Err(e) => {
            unknown("cannot be opened", &e);
            return None;
        }
    };
    match file.try_lock() {
        Ok(()) => return Some(file),
        Err(std::fs::TryLockError::WouldBlock) => {}
        Err(std::fs::TryLockError::Error(e)) => {
            unknown("cannot be locked", &e);
            return None;
        }
    }
    crate::log::warn(
        "worker",
        &format!(
            "another server process is working the jobs and mail of {db} (it holds the lock on {path}). This one answers requests, and its worker waits until that process is gone: what is queued through this server is run by the other one's worker when that next looks. On SQLite, run one server process per database file"
        ),
    );
    match file.lock() {
        Ok(()) => {
            crate::log::info("worker", &format!("the other server process of {db} is gone: this server's worker takes over"));
            Some(file)
        }
        Err(e) => {
            unknown("cannot be locked", &e);
            None
        }
    }
}

/// On PostgreSQL: `OR <the worker that made the claim in `claimed_by` is gone>`, for a
/// condition on a claim. Such a worker named its claims `p<key>-...` and its session held
/// the advisory lock `(WORKER_LOCK, key)`; the lock went with the session. `pg_locks` shows
/// every lock of the server to every role. A claim under any other name (an earlier
/// version's, or a worker that could not take its lock) is never called gone here: its age
/// decides. On SQLite nothing: there the holder of the file's lock releases at its start.
fn or_gone(dialect: Dialect) -> String {
    match dialect {
        Dialect::Sqlite => String::new(),
        Dialect::Postgres => format!(
            " OR (CASE WHEN claimed_by ~ '^p[0-9]{{1,9}}-' THEN NOT EXISTS (SELECT 1 FROM pg_locks l WHERE l.locktype = 'advisory' AND l.granted \
             AND l.classid::bigint = {WORKER_LOCK} AND l.objid::bigint = substr(split_part(claimed_by, '-', 1), 2)::bigint AND l.objsubid = 2 \
             AND l.database = (SELECT d.oid FROM pg_database d WHERE d.datname = current_database())) ELSE FALSE END)"
        ),
    }
}

/// How long finished jobs, sent mail and sent outbound HTTP rows are kept before automatic
/// pruning (`KUMI_RETAIN_DAYS`, default 30; `0` keeps them forever).
pub const DEFAULT_RETAIN_DAYS: i64 = 30;

/// Validate worker-owned settings at server start (`KUMI_RETAIN_DAYS`).
#[cold]
#[inline(never)]
pub fn check_settings() -> Result<(), String> {
    parse_retain_days()?;
    Ok(())
}

fn parse_retain_days() -> Result<i64, String> {
    match std::env::var("KUMI_RETAIN_DAYS") {
        Ok(v) if !v.is_empty() => {
            v.parse::<i64>().ok().filter(|n| *n >= 0).ok_or_else(|| format!("KUMI_RETAIN_DAYS must be a whole number of days (0 or more), and is {v:?}"))
        }
        _ => Ok(DEFAULT_RETAIN_DAYS),
    }
}

fn retain_days() -> i64 {
    parse_retain_days().unwrap_or(DEFAULT_RETAIN_DAYS)
}

/// Remove completed jobs, sent mail and sent outbound HTTP rows older than `before_ms`.
/// Pending, retrying and failed-for-good rows (`done_ms IS NULL` / `sent_ms IS NULL`) are never touched.
#[cold]
#[inline(never)]
pub fn sweep_finished(conn: &mut dyn Conn, dialect: Dialect, before_ms: i64) -> Result<u64, DbError> {
    let mut removed = 0u64;
    let t = Val::Int(before_ms);
    if !nothing_to_do(conn, dialect, "SELECT 1 FROM kumi_jobs WHERE done_ms IS NOT NULL AND done_ms < ?1 LIMIT 1", std::slice::from_ref(&t))? {
        removed += write(conn, dialect, |c| c.exec("DELETE FROM kumi_jobs WHERE done_ms IS NOT NULL AND done_ms < ?1", std::slice::from_ref(&t)))?;
    }
    if !nothing_to_do(conn, dialect, "SELECT 1 FROM kumi_outbox WHERE sent_ms IS NOT NULL AND sent_ms < ?1 LIMIT 1", std::slice::from_ref(&t))? {
        removed += write(conn, dialect, |c| c.exec("DELETE FROM kumi_outbox WHERE sent_ms IS NOT NULL AND sent_ms < ?1", std::slice::from_ref(&t)))?;
    }
    if !nothing_to_do(conn, dialect, "SELECT 1 FROM kumi_http WHERE sent_ms IS NOT NULL AND sent_ms < ?1 LIMIT 1", std::slice::from_ref(&t))? {
        removed += write(conn, dialect, |c| c.exec("DELETE FROM kumi_http WHERE sent_ms IS NOT NULL AND sent_ms < ?1", std::slice::from_ref(&t)))?;
    }
    if !nothing_to_do(conn, dialect, "SELECT 1 FROM kumi_ratelimits WHERE window_end_ms < ?1 LIMIT 1", std::slice::from_ref(&t))? {
        removed += write(conn, dialect, |c| c.exec("DELETE FROM kumi_ratelimits WHERE window_end_ms < ?1", std::slice::from_ref(&t)))?;
    }
    Ok(removed)
}

/// Where a job's run stands, as one word shared by the worker and the job's connection.
const RUNNING: u8 = 0;
/// The commit has begun (or is over): the run is no longer given up on.
const COMMITTING: u8 = 1;
/// The worker gave the run up: nothing more reaches the database, and above all not the commit.
const GIVEN_UP: u8 = 2;

/// Outcome of one job inside a batch run.
struct JobOutcome {
    idx: usize,
    now: i64,
    micros: i64,
    result: Result<(), (String, String)>,
    lost: bool,
}

/// What the job runner thread hands back when a batch finishes (or stops on error/lost claim).
struct BatchRan {
    conn: Box<dyn Conn>,
    outcomes: Vec<JobOutcome>,
    /// The transaction the batch ran in could not be kept because of one of its jobs: nothing
    /// of it is in the database, and which job is to blame shows when each runs by itself.
    broken: bool,
}

/// A run that was given up on and whose script has not returned (SQLite, where its
/// transaction holds the database's write lock until it does).
struct Stuck {
    back: Receiver<BatchRan>,
    job: ClaimedJob,
    claim: String,
    error: String,
}

struct JobItem {
    run: fn(&mut Env, &str) -> Result<(), String>,
    script: &'static str,
    id: i64,
    payload: String,
    seed: u64,
    attempt: i64,
    step: Option<String>,
    dedupe_key: Option<String>,
    max_attempts: Option<i64>,
    conc_key: Option<String>,
    conc_limit: Option<i64>,
}

struct BatchTask {
    next_sched: Option<i64>,
    conn: Box<dyn Conn>,
    dialect: Dialect,
    claim: String,
    items: Vec<JobItem>,
    watch: Arc<AtomicU8>,
    session: Arc<AtomicI64>,
    started_mono_ms: Arc<AtomicU64>,
    current_limit_ms: Arc<AtomicU64>,
    current_idx: Arc<AtomicUsize>,
}

/// A claim holds at most JOB_BATCH jobs. Yield between jobs when another writer has
/// waited through a slice, even if some of the claim remains.
const WRITER_YIELD_SLICE: Duration = Duration::from_micros(2750);

/// A persistent thread that runs batches of claimed jobs, avoiding both thread spawns and
/// per-job channel round-trips. Abandoned (and lazily replaced) only on timeout or thread exit.
struct Runner {
    send: Sender<BatchTask>,
    back: Receiver<BatchRan>,
    watch: Arc<AtomicU8>,
    session: Arc<AtomicI64>,
    started_mono_ms: Arc<AtomicU64>,
    current_limit_ms: Arc<AtomicU64>,
    current_idx: Arc<AtomicUsize>,
}

impl Runner {
    fn spawn() -> Result<Runner, String> {
        let (send, rx) = std::sync::mpsc::channel::<BatchTask>();
        let (tx, back) = std::sync::mpsc::channel::<BatchRan>();
        let body = move || {
            while let Ok(task) = rx.recv() {
                let BatchTask { next_sched, mut conn, dialect, claim, items, watch, session, started_mono_ms, current_limit_ms, current_idx } = task;
                if dialect == Dialect::Postgres
                    && session.load(Ordering::Relaxed) == 0
                    && let Ok(Some(Val::Int(n))) = conn.query("SELECT pg_backend_pid()", &[]).map(|r| r.first().and_then(|r| r.first().cloned()))
                {
                    session.store(n, Ordering::SeqCst);
                }
                let mut outcomes = Vec::with_capacity(items.len());
                // A failed batch has no outcomes: every claim goes back
                // to the front for one run in its own transaction. Jobs
                // that can do outbound work are always sent alone.
                let batched = dialect == Dialect::Sqlite && items.len() > 1;
                let mut broken = batched && conn.begin(true).is_err();
                if !broken {
                    let batch_start = Instant::now();
                    for (idx, item) in items.into_iter().enumerate() {
                        if watch.load(Ordering::Acquire) == GIVEN_UP {
                            break;
                        }
                        let now = now_ms();
                        let item_limit_ms = policy_of(item.script).timeout_secs.map(Duration::from_secs).unwrap_or_else(job_timeout).as_millis() as u64;
                        current_idx.store(idx, Ordering::Release);
                        current_limit_ms.store(item_limit_ms.max(1), Ordering::Release);
                        started_mono_ms.store(crate::server::mono_ms().max(1), Ordering::Release);
                        // A timeout racing the first job must stay final.
                        if watch.compare_exchange(COMMITTING, RUNNING, Ordering::SeqCst, Ordering::SeqCst) == Err(GIVEN_UP) {
                            break;
                        }
                        let t0 = Instant::now();
                        let mut inner;
                        let db: &mut dyn Conn = if batched {
                            inner = crate::server::BatchWriteConn::new(&mut *conn, true);
                            &mut inner
                        } else {
                            &mut *conn
                        };
                        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let mut on = Claimed { conn: db, job: item.id, claim: &claim, dialect, lost: false, state: watch.clone() };
                            let ran = {
                                let _active = crate::run::enter_active_job(crate::run::ActiveJob {
                                    script: item.script,
                                    payload: item.payload.clone(),
                                    step: item.step,
                                    dedupe_key: item.dedupe_key,
                                    attempt: item.attempt,
                                    max_attempts: item.max_attempts,
                                    conc_key: item.conc_key,
                                    conc_limit: item.conc_limit,
                                    started: Some(t0),
                                });
                                let mut env = Env {
                                    conn: &mut on,
                                    now_ms: now,
                                    seed: item.seed,
                                    job: Some(item.id),
                                    body: &[],
                                    meta: None,
                                    cookies: &[],
                                    api_key: None,
                                    auth_refused: None,
                                };
                                (item.run)(&mut env, &item.payload)
                            };
                            (ran, on.lost)
                        }));
                        let (result, lost) = match ran {
                            Ok((ran, lost)) => (ran.map_err(|e| (code_of(&e), e)), lost),
                            Err(_) => (Err(("panic".to_string(), "panicked".to_string())), false),
                        };
                        // A rollback inside a shared transaction poisons the batch.
                        // A single job, including a retry with keep_jobs, commits
                        // or rolls back its own work as usual.
                        if db.rollback().is_err() && batched {
                            broken = true;
                            break;
                        }
                        let stop = result.is_err() || lost;
                        outcomes.push(JobOutcome { idx, now, micros: t0.elapsed().as_micros() as i64, result, lost });
                        if stop || next_sched.is_some_and(|due| now_ms() >= due) || (conn.writers_waiting() && batch_start.elapsed() >= WRITER_YIELD_SLICE) {
                            break;
                        }
                    }
                    if batched {
                        // Even a job that did not call commit must close the timeout race
                        // before the runner commits the jobs ahead of it.
                        let abandoned = watch.compare_exchange(RUNNING, COMMITTING, Ordering::SeqCst, Ordering::SeqCst) == Err(GIVEN_UP);
                        if !broken && !abandoned && conn.commit().is_err() {
                            broken = true;
                        }
                        if broken || abandoned {
                            let _ = conn.rollback();
                            outcomes.clear();
                        }
                    }
                }
                started_mono_ms.store(0, Ordering::Release);
                // Nobody may be waiting any more: then the connection and thread end here.
                if tx.send(BatchRan { conn, outcomes, broken }).is_err() {
                    break;
                }
            }
        };
        std::thread::Builder::new()
            .name("kumi-job".into())
            .stack_size(crate::server::SCRIPT_STACK)
            .spawn(body)
            .map_err(|e| format!("cannot start a thread for the job: {e}"))?;
        Ok(Runner {
            send,
            back,
            watch: Arc::new(AtomicU8::new(RUNNING)),
            session: Arc::new(AtomicI64::new(0)),
            started_mono_ms: Arc::new(AtomicU64::new(0)),
            current_limit_ms: Arc::new(AtomicU64::new(0)),
            current_idx: Arc::new(AtomicUsize::new(0)),
        })
    }
}

/// What the worker remembers between passes.
struct State {
    /// The app's schedules, once `kumi_schedules` has been brought in line with them.
    scheds: Option<Schedules>,
    /// When the earliest schedule is due.
    next_sched: Option<i64>,
    /// This worker's name in `claimed_by`, different for every process.
    name: String,
    claims: u64,
    /// No delivery before this time (see `MAIL_PAUSE_MS`).
    mail_after: i64,
    /// The same pause for stored requests to other servers.
    http_after: i64,
    stuck: Option<Stuck>,
    /// The jobs of the claim `batch_claim` that are still to run, oldest first.
    batch: std::collections::VecDeque<ClaimedJob>,
    batch_claim: String,
    /// Short `<d|r><8-hex>` build fingerprint for detecting mixed builds sharing one runtime schema.
    build_tag: String,
    /// Last warning time per peer build tag (throttled to avoid spamming stderr).
    warned_peers: std::collections::HashMap<String, Instant>,
    /// Last time PostgreSQL peer builds were checked in `kumi_jobs`.
    last_peer_check: Option<Instant>,
    presence: Presence,
    runner: Option<Runner>,
    last_sample: Option<Instant>,
    /// How many of the next jobs run in a transaction of their own, because the one they
    /// shared could not be kept. Put back into a batch they would fail together for ever.
    alone: usize,
}

/// Short `<d|r><8-hex>` fingerprint of this server binary's mode, app name, routes and jobs.
pub(crate) fn build_tag(app: &crate::server::App, dev: bool) -> String {
    let mut buf = String::with_capacity(256);
    buf.push_str(app.name);
    buf.push('\n');
    for r in app.routes {
        buf.push_str(r.script);
        buf.push('\n');
    }
    for j in app.jobs {
        buf.push_str(j.script);
        buf.push('\n');
    }
    let h = crate::sha::sha256(buf.as_bytes());
    let mode = if dev { 'd' } else { 'r' };
    format!("{mode}{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3])
}

/// Current and peak resident memory in MiB on Linux (`/proc/self/status`, zero unsafe).
pub(crate) fn process_rss_mb() -> Option<(u64, u64)> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        let mut rss_kb = None;
        let mut peak_kb = None;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                rss_kb = rest.split_whitespace().next().and_then(|n| n.parse::<u64>().ok());
            } else if let Some(rest) = line.strip_prefix("VmHWM:") {
                peak_kb = rest.split_whitespace().next().and_then(|n| n.parse::<u64>().ok());
            }
            if rss_kb.is_some() && peak_kb.is_some() {
                break;
            }
        }
        let rss = rss_kb?;
        Some((rss / 1024, peak_kb.unwrap_or(rss) / 1024))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn format_rss_suffix(rss: Option<(u64, u64)>) -> String {
    match rss {
        Some((cur, peak)) => format!(" (rss {cur} MB, peak {peak} MB)"),
        None => String::new(),
    }
}

/// Check `kumi_jobs` on PostgreSQL for recent claims from a different build tag sharing this
/// `runtime_schema`, and log a throttled warning when detected.
fn warn_if_mixed_builds(conn: &mut dyn Conn, state: &mut State, now: i64) {
    if state.last_peer_check.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
        return;
    }
    state.last_peer_check = Some(Instant::now());
    let Ok(rows) = conn.query(
        "SELECT DISTINCT split_part(claimed_by, '-', 2) FROM kumi_jobs \
         WHERE claimed_by ~ '^p[0-9]{1,9}-[dr][0-9a-f]{8}-' AND claimed_ms IS NOT NULL AND claimed_ms >= ?1",
        &[Val::Int(now - 120_000)],
    ) else {
        return;
    };
    for row in rows {
        let Some(Val::Text(peer)) = row.first() else { continue };
        if peer.is_empty() || peer == &state.build_tag {
            continue;
        }
        if state.warned_peers.get(peer).is_some_and(|t| t.elapsed() < Duration::from_secs(300)) {
            continue;
        }
        state.warned_peers.insert(peer.clone(), Instant::now());
        let ours_dev = state.build_tag.starts_with('d');
        let peer_dev = peer.starts_with('d');
        if ours_dev != peer_dev {
            crate::log::warn(
                "worker",
                &format!(
                    "a dev server and a release server are sharing this runtime_schema (this build: {}, peer: {peer}): they will claim each other's jobs and schedules. Give each environment its own [db] runtime_schema, or set KUMI_SCHEDULES=off locally",
                    state.build_tag
                ),
            );
        } else {
            crate::log::warn(
                "worker",
                &format!(
                    "another build ({peer}) is active on this runtime_schema alongside this build ({}). This is normal during a rolling deploy; if both stay running, give each environment its own [db] runtime_schema",
                    state.build_tag
                ),
            );
        }
    }
}

impl State {
    fn new(build_tag: String) -> State {
        State {
            scheds: None,
            next_sched: None,
            name: format!("{:016x}", crate::run::fresh_seed()),
            claims: 0,
            mail_after: 0,
            http_after: 0,
            stuck: None,
            batch: Default::default(),
            batch_claim: String::new(),
            build_tag,
            warned_peers: std::collections::HashMap::new(),
            last_peer_check: None,
            presence: Presence::default(),
            runner: None,
            last_sample: None,
            alone: 0,
        }
    }

    /// On PostgreSQL: see that this worker's session holds its advisory lock, and name the
    /// worker after the lock's key. Asked before every pass: a session that the database or
    /// the network ended is replaced, under a new key and a new name, before anything more
    /// is claimed. When no session or lock can be had, the worker goes by a name that says
    /// nothing, and its claims are released by their age.
    fn attend(&mut self, s: &Shared) {
        if let Some(session) = &mut self.presence.session {
            if session.checkout(true) && !session.broken() {
                return;
            }
            self.presence.session = None;
            self.name = format!("{:016x}", crate::run::fresh_seed());
        }
        let Ok(mut session) = s.backend.connect() else { return };
        for _ in 0..8 {
            // A key no living worker of this database has: the lock itself says so.
            let key = (crate::run::fresh_seed() % 999_999_999) as i64 + 1;
            let got = session.query("SELECT CASE WHEN pg_try_advisory_lock(?1::int, ?2::int) THEN 1 ELSE 0 END", &[Val::Int(WORKER_LOCK), Val::Int(key)]);
            match got.as_ref().map(|rows| rows.first().and_then(|r| r.first())) {
                Ok(Some(Val::Int(1))) => {
                    self.name = format!("p{key}-{}-{:08x}", self.build_tag, (crate::run::fresh_seed() & 0xffff_ffff) as u32);
                    self.presence.session = Some(session);
                    return;
                }
                Ok(_) => {}
                Err(_) => return,
            }
        }
    }
}

pub fn run(s: &Shared) {
    run_caps::<{ crate::server::CAP_ALL }>(s);
}

pub fn run_caps<const CAPS: u32>(s: &Shared) {
    // Only the two delivery hooks depend on the app's capabilities. Keep the
    // scheduler, claims, retry and transaction logic in one compiled copy.
    let mail = (CAPS & crate::server::CAP_MAIL != 0).then_some(drain_mail as Delivery);
    let http = (CAPS & crate::server::CAP_HTTP != 0).then_some(deliver_http as Delivery);
    run_worker(s, mail, http)
}

type Delivery = fn(&mut dyn Conn, Dialect, &mut State) -> Result<(), DbError>;

fn drain_mail(conn: &mut dyn Conn, dialect: Dialect, state: &mut State) -> Result<(), DbError> {
    // One SMTP connection for the pass, opened at its first message and closed here.
    let mut mailer = Mailer::default();
    deliver_mail(conn, dialect, state, &mut |m| mailer.deliver(m)).map(|_| ())
}

#[inline(never)]
fn run_worker(s: &Shared, mail: Option<Delivery>, http: Option<Delivery>) {
    crate::log::install_panic_hook();
    let mut state = State::new(build_tag(s.app, s.cfg.dev));
    if s.backend.dialect() == Dialect::Sqlite {
        // Waits here for as long as another process works this file.
        state.presence.file = sole_worker(&s.cfg.db);
        state.presence.sweep = state.presence.file.is_some();
    }
    loop {
        if s.backend.dialect() == Dialect::Postgres {
            state.attend(s);
        }
        let wait = match pass(s, &mut state, mail, http) {
            Ok(wait) => wait,
            Err(e) => {
                crate::log::error("worker", &e);
                Some(Duration::from_secs(30))
            }
        };
        s.wait_wake(wait);
    }
}

/// The error code of a failed job, from what the generated `run_job` returns: the code, then
/// a space or a colon, then the detail.
pub fn code_of(error: &str) -> String {
    error.split([' ', ':']).next().filter(|c| !c.is_empty()).unwrap_or("error").to_string()
}

/// Run one statement that writes, outside a script call. On SQLite it queues with the other
/// writers as a transaction of its own; on PostgreSQL it runs as it is, and is tried again
/// when the database stopped it for colliding with another statement.
fn write<T>(conn: &mut dyn Conn, dialect: Dialect, mut run: impl FnMut(&mut dyn Conn) -> Result<T, DbError>) -> Result<T, DbError> {
    if dialect == Dialect::Sqlite {
        conn.begin(true)?;
        return match run(conn).and_then(|v| conn.commit().map(|()| v)) {
            Ok(v) => Ok(v),
            Err(e) => {
                let _ = conn.rollback();
                Err(e)
            }
        };
    }
    let mut tries = 0;
    loop {
        match run(conn) {
            Err(e) if crate::postgres::retryable(&e) && tries < 5 => tries += 1,
            other => return other,
        }
    }
}

/// On PostgreSQL a row another transaction holds locked is passed over instead of waited for.
fn skip_locked(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Postgres => " FOR UPDATE SKIP LOCKED",
        Dialect::Sqlite => "",
    }
}

/// The condition of a claim: the rows `select` finds, oldest first. On SQLite up to `limit`
/// of them. On PostgreSQL always one, as a scalar subquery: that is run once, where an
/// `IN (SELECT ... LIMIT n FOR UPDATE SKIP LOCKED)` may be run again for every row the
/// update looks at and so claim more rows than it was asked for.
fn oldest(dialect: Dialect, select: &str, limit: usize) -> String {
    match dialect {
        Dialect::Postgres => format!("id = ({select} LIMIT 1 FOR UPDATE SKIP LOCKED)"),
        Dialect::Sqlite => format!("id IN ({select} LIMIT {})", limit.max(1)),
    }
}

/// A job this worker has claimed.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimedJob {
    pub id: i64,
    pub script: String,
    pub payload: String,
    /// How often it has failed before.
    pub attempts: i64,
    pub step: Option<String>,
    pub dedupe_key: Option<String>,
    pub max_attempts: Option<i64>,
    pub conc_key: Option<String>,
    pub conc_limit: Option<i64>,
}

/// True when a look that takes no turn says there is nothing for `sql` to change. Only on
/// SQLite, where the write that would find that out waits in the writers' line; on
/// PostgreSQL the claim itself is the one statement and is asked directly.
fn nothing_to_do(conn: &mut dyn Conn, dialect: Dialect, sql: &str, args: &[Val]) -> Result<bool, DbError> {
    Ok(dialect == Dialect::Sqlite && conn.query(sql, args)?.is_empty())
}

/// Claim the oldest job that is due and that nobody has claimed, as `claim` (a name no other
/// claim has). `None` when there is none.
pub fn claim_job(conn: &mut dyn Conn, dialect: Dialect, now: i64, claim: &str) -> Result<Option<ClaimedJob>, DbError> {
    Ok(claim_jobs(conn, dialect, now, claim, 1)?.into_iter().next())
}

/// Claim the oldest jobs that are due and that nobody has claimed, all as `claim`: at most
/// `limit` of them on SQLite, one on PostgreSQL whatever the limit (`oldest`). They come back
/// oldest first, which is the order to run them in.
pub fn claim_jobs(conn: &mut dyn Conn, dialect: Dialect, now: i64, claim: &str, limit: usize) -> Result<Vec<ClaimedJob>, DbError> {
    const CONC_OK: &str = "(conc_limit IS NULL OR (SELECT COUNT(*) FROM kumi_jobs active WHERE active.script = kumi_jobs.script AND COALESCE(active.conc_key, '') = COALESCE(kumi_jobs.conc_key, '') AND active.done_ms IS NULL AND active.claimed_ms IS NOT NULL) < conc_limit)";
    use crate::db::Arg;
    const DUE: &str = "done_ms IS NULL AND attempts < COALESCE(max_attempts, ?3) AND run_at_ms <= ?1 AND claimed_ms IS NULL";
    const FIELDS: &str = "id, script, payload, attempts, step, dedupe_key, max_attempts, conc_key, conc_limit";
    fn read(row: &mut crate::db::RowRef<'_>) -> Result<ClaimedJob, DbError> {
        Ok(ClaimedJob {
            id: row.int()?,
            script: row.text()?,
            payload: row.text()?,
            attempts: row.int()?,
            step: row.opt_text()?,
            dedupe_key: row.opt_text()?,
            max_attempts: row.opt_int()?,
            conc_key: row.opt_text()?,
            conc_limit: row.opt_int()?,
        })
    }
    let args = [Arg::Int(now), Arg::Text(claim), Arg::Int(MAX_ATTEMPTS)];
    if dialect == Dialect::Sqlite {
        if nothing_to_do(
            conn,
            dialect,
            "SELECT 1 FROM kumi_jobs WHERE done_ms IS NULL AND attempts < COALESCE(max_attempts, ?2) AND run_at_ms <= ?1 AND claimed_ms IS NULL LIMIT 1",
            &[Val::Int(now), Val::Int(MAX_ATTEMPTS)],
        )? {
            return Ok(Vec::new());
        }
        // BEGIN IMMEDIATE fixes the order for both statements. Read the
        // prefix once, directly into its final order, without SQLite's
        // temporary RETURNING table. Never fold a limited job into the
        // prefix, even if a different release enqueued it.
        let limit = limit.clamp(1, i64::MAX as usize) as i64;
        return write(conn, dialect, |c| {
            let mut jobs = Vec::new();
            let mut limited = false;
            c.query_each(
                &format!("SELECT {FIELDS} FROM kumi_jobs WHERE {DUE} ORDER BY run_at_ms, id LIMIT ?4"),
                &[Arg::Int(now), Arg::Null, Arg::Int(MAX_ATTEMPTS), Arg::Int(limit)],
                "claim_jobs",
                &[],
                &mut |row| {
                    if !limited {
                        let job = read(row)?;
                        limited = job.conc_limit.is_some();
                        if !limited {
                            jobs.push(job);
                        }
                    }
                    Ok(())
                },
            )?;
            if !jobs.is_empty() {
                let n = c.exec_args(&format!("UPDATE kumi_jobs SET claimed_ms = ?1, claimed_by = ?2 WHERE id IN (SELECT id FROM kumi_jobs WHERE {DUE} ORDER BY run_at_ms, id LIMIT ?4)"),
                    &[Arg::Int(now), Arg::Text(claim), Arg::Int(MAX_ATTEMPTS), Arg::Int(jobs.len() as i64)])?;
                if n != jobs.len() as u64 {
                    return Err(DbError("job queue changed while claiming jobs".into()));
                }
            } else if limited {
                // Pick exactly one eligible job so this claim cannot itself exceed a limit.
                c.query_each(&format!("UPDATE kumi_jobs SET claimed_ms = ?1, claimed_by = ?2 WHERE id = (SELECT id FROM kumi_jobs WHERE {DUE} AND {CONC_OK} ORDER BY run_at_ms, id LIMIT 1) RETURNING {FIELDS}"),
                    &args, "claim_jobs", &[], &mut |row| { jobs.push(read(row)?); Ok(()) })?;
            }
            Ok(jobs)
        });
    }
    let due = format!("{DUE} AND {CONC_OK} AND (conc_limit IS NULL OR pg_try_advisory_xact_lock(20261206, hashtext(script || ':' || COALESCE(conc_key, ''))))");
    let sql = format!(
        "UPDATE kumi_jobs SET claimed_ms = ?1, claimed_by = ?2 WHERE {} AND done_ms IS NULL AND claimed_ms IS NULL RETURNING {FIELDS}",
        oldest(dialect, &format!("SELECT id FROM kumi_jobs WHERE {due} ORDER BY run_at_ms, id"), limit)
    );
    write(conn, dialect, |c| {
        let mut jobs = Vec::new();
        c.query_each(&sql, &args, "claim_jobs", &[], &mut |row| {
            jobs.push(read(row)?);
            Ok(())
        })?;
        Ok(jobs)
    })
}

/// Give back every job that `claim` still holds and that is not done, with nothing counted
/// against it: the jobs of a batch that was cut short before it came to them.
pub fn free_claim(conn: &mut dyn Conn, dialect: Dialect, claim: &str) -> Result<u64, DbError> {
    write(conn, dialect, |c| c.exec("UPDATE kumi_jobs SET claimed_ms = NULL, claimed_by = NULL WHERE claimed_by = ?1 AND done_ms IS NULL", &[claim.into()]))
}

/// Release the claims of workers that stopped before finishing: every claim on a job that
/// is older than `JOB_CLAIM_MS`, or (PostgreSQL) whose worker is known to be gone, and whose
/// row no running transaction holds. Each counts as a failed attempt of its job. Returns how
/// many were released.
pub fn release_stale_jobs(conn: &mut dyn Conn, dialect: Dialect, now: i64) -> Result<u64, DbError> {
    release_jobs(conn, dialect, now, now - JOB_CLAIM_MS)
}

/// On SQLite, for the worker that has just got the lock of the database file: release
/// everything a process that is gone had claimed, whatever its age. Jobs as
/// `release_stale_jobs` does (the one that was running counts an attempt); messages and
/// stored requests are free again with nothing counted, as when their claim runs out.
/// Returns how many jobs, messages and stored requests were released.
pub fn release_left_behind(conn: &mut dyn Conn, now: i64) -> Result<(u64, u64, u64), DbError> {
    let jobs = release_jobs(conn, Dialect::Sqlite, now, i64::MAX)?;
    let mut free = |table: &str| -> Result<u64, DbError> {
        if nothing_to_do(conn, Dialect::Sqlite, &format!("SELECT 1 FROM {table} WHERE sent_ms IS NULL AND claimed_ms IS NOT NULL LIMIT 1"), &[])? {
            return Ok(0);
        }
        let sql = format!("UPDATE {table} SET claimed_ms = NULL, claimed_by = NULL WHERE sent_ms IS NULL AND claimed_ms IS NOT NULL");
        write(conn, Dialect::Sqlite, |c| c.exec(&sql, &[]))
    };
    Ok((jobs, free("kumi_outbox")?, free("kumi_http")?))
}

/// Release every claim on a job that was made at `before` or earlier, or (PostgreSQL) whose
/// worker is known to be gone.
fn release_jobs(conn: &mut dyn Conn, dialect: Dialect, now: i64, before: i64) -> Result<u64, DbError> {
    const STALE: &str = "done_ms IS NULL AND claimed_ms IS NOT NULL AND claimed_ms <= ?3";
    let error = "the worker that had taken this job stopped before finishing it";
    if dialect == Dialect::Sqlite {
        if nothing_to_do(conn, dialect, &format!("SELECT 1 FROM kumi_jobs WHERE {} LIMIT 1", STALE.replace("?3", "?1")), &[Val::Int(before)])? {
            return Ok(0);
        }
        // A claim may hold several jobs (`claim_jobs`), which ran one after another: the
        // worker stopped in the first that is still waiting, and had not come to the others.
        // That one counts an attempt; all of them are free again.
        let head = "UPDATE kumi_jobs SET attempts = attempts + 1, error = ?1 WHERE id IN (\
             SELECT j.id FROM kumi_jobs j WHERE j.done_ms IS NULL AND j.claimed_ms IS NOT NULL AND j.claimed_ms <= ?2 \
             AND NOT EXISTS (SELECT 1 FROM kumi_jobs e WHERE e.claimed_by = j.claimed_by AND e.done_ms IS NULL AND e.claimed_ms IS NOT NULL \
               AND (e.run_at_ms < j.run_at_ms OR (e.run_at_ms = j.run_at_ms AND e.id < j.id))))";
        let all = format!("UPDATE kumi_jobs SET run_at_ms = ?1, claimed_ms = NULL, claimed_by = NULL WHERE {}", STALE.replace("?3", "?2"));
        return write(conn, dialect, |c| {
            c.exec(head, &[error.into(), Val::Int(before)])?;
            c.exec(&all, &[Val::Int(now), Val::Int(before)])
        });
    }
    // A run in progress holds its row locked: it is passed over, however old its claim.
    let stale = format!("done_ms IS NULL AND claimed_ms IS NOT NULL AND (claimed_ms <= ?3{})", or_gone(dialect));
    let sql = format!(
        "UPDATE kumi_jobs SET attempts = attempts + 1, error = ?1, run_at_ms = ?2, claimed_ms = NULL, claimed_by = NULL \
         WHERE id IN (SELECT id FROM kumi_jobs WHERE {stale} FOR UPDATE SKIP LOCKED) AND {stale}"
    );
    write(conn, dialect, |c| c.exec(&sql, &[error.into(), Val::Int(now), Val::Int(before)]))
}

/// A job's run failed: count the attempt, keep the error, say when to try again, and give
/// the claim up. False when the row was no longer this claim's (another worker took the job
/// over, or it is done): then nothing is counted.
pub fn fail_job(conn: &mut dyn Conn, dialect: Dialect, job: &ClaimedJob, claim: &str, error: &str, now: i64) -> Result<bool, DbError> {
    let pol = policy_of(&job.script);
    let delay = backoff_for(job.attempts, pol.backoff_ms, pol.max_backoff_ms);
    let changed = write(conn, dialect, |c| {
        c.exec(
            "UPDATE kumi_jobs SET attempts = attempts + 1, error = ?1, run_at_ms = ?2, claimed_ms = NULL, claimed_by = NULL WHERE id = ?3 AND claimed_by = ?4 AND done_ms IS NULL",
            &[error.into(), Val::Int(now + delay), Val::Int(job.id), claim.into()],
        )
    })?;
    Ok(changed == 1)
}

/// How long a job whose script this build does not have is left alone before it is looked at again.
const UNKNOWN_JOB_MS: i64 = 60_000;

/// A claimed job names a script this build does not have. That is no failure of the job: with
/// two releases serving one database (a rolling deploy) it belongs to the other one, whose
/// worker will run it. The claim is given up, nothing is counted, and this worker leaves the
/// job alone for a minute. (After a job was renamed without a migration renaming the queued
/// rows, it stays in the queue with this error until that is done.)
pub fn defer_unknown_job(conn: &mut dyn Conn, dialect: Dialect, job: &ClaimedJob, claim: &str, now: i64) -> Result<(), DbError> {
    let error = format!("no job script named {} in the build that looked at it last; it waits for a build that has one", job.script);
    write(conn, dialect, |c| {
        c.exec(
            "UPDATE kumi_jobs SET error = ?1, run_at_ms = ?2, claimed_ms = NULL, claimed_by = NULL WHERE id = ?3 AND claimed_by = ?4 AND done_ms IS NULL",
            &[error.as_str().into(), Val::Int(now + UNKNOWN_JOB_MS), Val::Int(job.id), claim.into()],
        )
    })
    .map(|_| ())
}

/// The connection a claimed job runs on. Whatever the script declares, its transaction is a
/// write transaction, and its first statement takes the job's queue row under this worker's
/// claim. The row stays locked until the transaction ends, so the job cannot be taken over
/// while it runs; and when the claim is gone (the worker stalled for longer than the claim
/// stands and another one took the job), the transaction does not start and the body is
/// not run.
pub struct Claimed<'a> {
    conn: &'a mut dyn Conn,
    job: i64,
    claim: &'a str,
    dialect: Dialect,
    /// The claim was gone when a transaction was to begin.
    pub lost: bool,
    /// `RUNNING`, `COMMITTING` or `GIVEN_UP`: shared with the worker that watches the clock.
    state: Arc<AtomicU8>,
}

impl<'a> Claimed<'a> {
    pub fn new(conn: &'a mut dyn Conn, job: i64, claim: &'a str) -> Claimed<'a> {
        Claimed::for_dialect(conn, job, claim, Dialect::Postgres)
    }

    pub fn for_dialect(conn: &'a mut dyn Conn, job: i64, claim: &'a str, dialect: Dialect) -> Claimed<'a> {
        Claimed { conn, job, claim, dialect, lost: false, state: Arc::new(AtomicU8::new(RUNNING)) }
    }

    /// The handle through which the run is given up on (`give_up`).
    pub fn watch(&self) -> Arc<AtomicU8> {
        self.state.clone()
    }

    /// An error for everything that is asked of the connection after the run was given up on.
    fn open(&self) -> Result<(), DbError> {
        match self.state.load(Ordering::SeqCst) {
            GIVEN_UP => Err(DbError(format!(
                "job #{} ran past KUMI_JOB_TIMEOUT and was given up on: nothing more runs on its connection and nothing it did is committed",
                self.job
            ))),
            _ => Ok(()),
        }
    }
}

/// Give a run up, unless its commit has begun. True when it was given up: from then on its
/// connection refuses everything, the commit included.
pub fn give_up(watch: &AtomicU8) -> bool {
    watch.compare_exchange(RUNNING, GIVEN_UP, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

impl Claimed<'_> {
    fn begin_with(&mut self, read_committed: bool) -> Result<(), DbError> {
        self.open()?;
        // A new attempt after a commit that failed: the run is under way again.
        let _ = self.state.compare_exchange(COMMITTING, RUNNING, Ordering::SeqCst, Ordering::SeqCst);
        let mut attempt = 0u32;
        loop {
            if read_committed {
                self.conn.begin_read_committed(true)?;
            } else {
                self.conn.begin(true)?;
            }
            let took = if self.dialect == Dialect::Sqlite {
                // On SQLite `BEGIN IMMEDIATE` already holds the exclusive write lock, so checking
                // the claim with a read avoids an extra indexed B-tree update right before `finish`.
                self.conn
                    .query_one(
                        "SELECT 1 FROM kumi_jobs WHERE id = ?1 AND claimed_by = ?2 AND done_ms IS NULL",
                        &[crate::db::Arg::Int(self.job), crate::db::Arg::Text(self.claim)],
                        "claim_check",
                        &[],
                        &mut |_| Ok(()),
                    )
                    .map(u64::from)
            } else {
                self.conn.exec_args(
                    "UPDATE kumi_jobs SET claimed_ms = ?1 WHERE id = ?2 AND claimed_by = ?3 AND done_ms IS NULL",
                    &[crate::db::Arg::Int(now_ms()), crate::db::Arg::Int(self.job), crate::db::Arg::Text(self.claim)],
                )
            };
            match took {
                Ok(1) => return Ok(()),
                Ok(_) => return self.give_up(None),
                // The database stopped the statement for colliding with another transaction (a
                // worker looking through the queue at this moment). That says nothing about
                // whose the job is, so it is asked again: one row means it is still ours, none
                // that it was taken over. When it keeps colliding, the run fails as any other
                // and the claim is given up with it.
                Err(e) if crate::postgres::retryable(&e) => {
                    let _ = self.rollback();
                    if !crate::run::retry(&e, &mut attempt) {
                        return Err(e);
                    }
                }
                Err(e) => return self.give_up(Some(e)),
            }
        }
    }
}

impl Conn for Claimed<'_> {
    fn begin(&mut self, _write: bool) -> Result<(), DbError> {
        self.begin_with(false)
    }
    fn begin_read_committed(&mut self, _write: bool) -> Result<(), DbError> {
        self.begin_with(true)
    }
    fn commit(&mut self) -> Result<(), DbError> {
        // Either the commit goes ahead, or the run was given up first. Never both.
        if self.state.compare_exchange(RUNNING, COMMITTING, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            self.open()?;
        }
        self.conn.commit()
    }
    fn rollback(&mut self) -> Result<(), DbError> {
        self.conn.rollback()
    }
    fn exec(&mut self, sql: &str, args: &[Val]) -> Result<u64, DbError> {
        self.open()?;
        self.conn.exec(sql, args)
    }
    fn insert(&mut self, sql: &str, args: &[Val]) -> Result<i64, DbError> {
        self.open()?;
        self.conn.insert(sql, args)
    }
    fn query(&mut self, sql: &str, args: &[Val]) -> Result<Vec<Vec<Val>>, DbError> {
        self.open()?;
        self.conn.query(sql, args)
    }
    fn query_pipeline(&mut self, queries: &[(&str, &[Val])]) -> Result<Vec<Vec<Vec<Val>>>, DbError> {
        self.open()?;
        self.conn.query_pipeline(queries)
    }
    fn batch(&mut self, sql: &str) -> Result<(), DbError> {
        self.open()?;
        self.conn.batch(sql)
    }
    fn exec_args(&mut self, sql: &str, args: &[crate::db::Arg<'_>]) -> Result<u64, DbError> {
        self.open()?;
        self.conn.exec_args(sql, args)
    }
    fn insert_args(&mut self, sql: &str, args: &[crate::db::Arg<'_>]) -> Result<i64, DbError> {
        self.open()?;
        self.conn.insert_args(sql, args)
    }
    fn query_each(
        &mut self,
        sql: &str,
        args: &[crate::db::Arg<'_>],
        query: &'static str,
        cols: &'static [&'static str],
        f: &mut dyn FnMut(&mut crate::db::RowRef<'_>) -> Result<(), DbError>,
    ) -> Result<(), DbError> {
        self.open()?;
        self.conn.query_each(sql, args, query, cols, f)
    }
    fn query_one(
        &mut self,
        sql: &str,
        args: &[crate::db::Arg<'_>],
        query: &'static str,
        cols: &'static [&'static str],
        f: &mut dyn FnMut(&mut crate::db::RowRef<'_>) -> Result<(), DbError>,
    ) -> Result<bool, DbError> {
        self.open()?;
        self.conn.query_one(sql, args, query, cols, f)
    }
    fn take_topics(&mut self) -> Vec<String> {
        self.conn.take_topics()
    }
    fn broken(&self) -> bool {
        self.conn.broken()
    }
    fn take_stopped(&mut self) -> Option<DbError> {
        self.conn.take_stopped()
    }
}

impl Claimed<'_> {
    /// Leave no transaction open: whoever asked for one is told it did not begin.
    fn give_up(&mut self, error: Option<DbError>) -> Result<(), DbError> {
        let _ = self.rollback();
        match error {
            Some(e) => Err(e),
            None => {
                self.lost = true;
                Err(DbError(format!("{}: job #{} was taken over by another worker before this run began", crate::run::NOT_WAITING, self.job)))
            }
        }
    }
}

/// A message this worker has claimed.
struct ClaimedMail {
    id: i64,
    to: String,
    subject: String,
    body: String,
    html: Option<String>,
    reply_to: Option<String>,
    list_unsubscribe: Option<String>,
    from_addr: Option<String>,
    tags: Option<String>,
    idem_key: Option<String>,
    attempts: i64,
}

/// Claim the oldest messages that are due to be sent and that nobody holds a standing claim
/// on, all as `claim`: at most `limit` of them on SQLite, one on PostgreSQL. Oldest first.
fn claim_mails(conn: &mut dyn Conn, dialect: Dialect, now: i64, claim: &str, limit: usize) -> Result<Vec<ClaimedMail>, DbError> {
    // A message whose attempts were put back to 0 (the dashboard's "Send again") is due at once.
    // Free: never claimed, or the claim has stood its time, or (PostgreSQL) its worker is gone.
    let free = format!("(claimed_ms IS NULL OR claimed_ms <= ?4{})", or_gone(dialect));
    let due = format!("sent_ms IS NULL AND attempts < ?3 AND {free} AND (attempts = 0 OR retry_ms IS NULL OR retry_ms <= ?1)");
    let peek = format!("SELECT 1 FROM kumi_outbox WHERE {} LIMIT 1", due.replace("?3", "?2").replace("?4", "?3"));
    if nothing_to_do(conn, dialect, &peek, &[Val::Int(now), Val::Int(MAX_ATTEMPTS), Val::Int(now - MAIL_CLAIM_MS)])? {
        return Ok(Vec::new());
    }
    let sql = format!(
        "UPDATE kumi_outbox SET claimed_ms = ?1, claimed_by = ?2 WHERE {} AND sent_ms IS NULL AND {free} RETURNING id, to_addr, subject, body, html_body, reply_to, list_unsubscribe, from_addr, tags, idem_key, attempts",
        oldest(dialect, &format!("SELECT id FROM kumi_outbox WHERE {due} ORDER BY id"), limit)
    );
    let rows = write(conn, dialect, |c| c.query(&sql, &[Val::Int(now), claim.into(), Val::Int(MAX_ATTEMPTS), Val::Int(now - MAIL_CLAIM_MS)]))?;
    let opt_text = |v: &Val| match v {
        Val::Text(s) => Some(s.clone()),
        _ => None,
    };
    let mut mails: Vec<ClaimedMail> = rows
        .iter()
        .filter_map(|row| match row.as_slice() {
            [Val::Int(id), Val::Text(to), Val::Text(subject), Val::Text(body), html, reply_to, list_unsub, from_addr, tags, idem_key, Val::Int(attempts)] => {
                Some(ClaimedMail {
                    id: *id,
                    to: to.clone(),
                    subject: subject.clone(),
                    body: body.clone(),
                    html: opt_text(html),
                    reply_to: opt_text(reply_to),
                    list_unsubscribe: opt_text(list_unsub),
                    from_addr: opt_text(from_addr),
                    tags: opt_text(tags),
                    idem_key: opt_text(idem_key),
                    attempts: *attempts,
                })
            }
            _ => None,
        })
        .collect();
    mails.sort_by_key(|m| m.id);
    Ok(mails)
}

/// Give back the messages `claim` still holds and has not sent, with nothing counted: the
/// ones a pass did not come to. They are due as they were.
fn free_mails(conn: &mut dyn Conn, dialect: Dialect, claim: &str) -> Result<u64, DbError> {
    write(conn, dialect, |c| c.exec("UPDATE kumi_outbox SET claimed_ms = NULL, claimed_by = NULL WHERE claimed_by = ?1 AND sent_ms IS NULL", &[claim.into()]))
}

/// How a message was handed over, for the tests of a pass: the real ways, or a stand-in.
type Deliver<'a> = &'a mut dyn FnMut(&ClaimedMail) -> Result<Option<String>, String>;

/// Send the messages that are due: claimed a batch at a time, each marked sent as soon as it
/// went out. A delivery that fails counts against its message, ends the pass and starts the
/// pause (`MAIL_PAUSE_MS`); the messages of the batch that were not come to are given back
/// at once. Returns how many went out.
fn deliver_mail(conn: &mut dyn Conn, dialect: Dialect, state: &mut State, deliver: Deliver) -> Result<usize, DbError> {
    let mut sent = 0;
    while now_ms() >= state.mail_after {
        let claim = next_claim(state);
        let batch = claim_mails(conn, dialect, now_ms(), &claim, MAIL_BATCH)?;
        if batch.is_empty() {
            break;
        }
        let (began, count) = (Instant::now(), batch.len());
        let mut done = 0;
        for m in &batch {
            if began.elapsed() >= Duration::from_millis(MAIL_PASS_MS) {
                break;
            }
            done += 1;
            match deliver(m) {
                // It went out: say so whoever holds the claim by now, keeping any provider message id.
                Ok(provider_id) => {
                    let pid = provider_id.map_or(Val::Null, Val::Text);
                    write(conn, dialect, |c| {
                        c.exec(
                            "UPDATE kumi_outbox SET sent_ms = ?1, error = NULL, claimed_ms = NULL, claimed_by = NULL, provider_id = ?2 WHERE id = ?3 AND sent_ms IS NULL",
                            &[Val::Int(now_ms()), pid.clone(), Val::Int(m.id)],
                        )
                    })?;
                    sent += 1;
                }
                Err(e) => {
                    let now = now_ms();
                    state.mail_after = now + MAIL_PAUSE_MS;
                    write(conn, dialect, |c| {
                        c.exec(
                            "UPDATE kumi_outbox SET attempts = attempts + 1, error = ?1, retry_ms = ?2, claimed_ms = NULL, claimed_by = NULL WHERE id = ?3 AND claimed_by = ?4 AND sent_ms IS NULL",
                            &[Val::Text(e.clone()), Val::Int(now + mail_backoff_ms(m.attempts)), Val::Int(m.id), claim.as_str().into()],
                        )
                    })?;
                    break;
                }
            }
        }
        if done < count || now_ms() < state.mail_after {
            // Cut short: what was not come to is due again now, not when the claim runs out.
            free_mails(conn, dialect, &claim)?;
            break;
        }
    }
    Ok(sent)
}

/// Claim the oldest stored request that is due and that nobody holds a standing claim on.
fn claim_http(conn: &mut dyn Conn, dialect: Dialect, now: i64, claim: &str) -> Result<Option<crate::outbound::Stored>, DbError> {
    let peek = "SELECT 1 FROM kumi_http WHERE sent_ms IS NULL AND attempts < ?2 AND (claimed_ms IS NULL OR claimed_ms <= ?3) AND (attempts = 0 OR retry_ms IS NULL OR retry_ms <= ?1) LIMIT 1";
    if nothing_to_do(conn, dialect, peek, &[Val::Int(now), Val::Int(MAX_ATTEMPTS), Val::Int(now - MAIL_CLAIM_MS)])? {
        return Ok(None);
    }
    let free = format!("(claimed_ms IS NULL OR claimed_ms <= ?4{})", or_gone(dialect));
    let sql = format!(
        "UPDATE kumi_http SET claimed_ms = ?1, claimed_by = ?2 \
         WHERE id = (SELECT id FROM kumi_http WHERE sent_ms IS NULL AND attempts < ?3 AND {free} \
           AND (attempts = 0 OR retry_ms IS NULL OR retry_ms <= ?1) ORDER BY id LIMIT 1{}) \
         AND sent_ms IS NULL AND {free} RETURNING id, method, url, ctype, body, idem_key, secret, header, attempts, own_headers",
        skip_locked(dialect)
    );
    let rows = write(conn, dialect, |c| c.query(&sql, &[Val::Int(now), claim.into(), Val::Int(MAX_ATTEMPTS), Val::Int(now - MAIL_CLAIM_MS)]))?;
    let text = |v: &Val| match v {
        Val::Text(s) => Some(s.clone()),
        _ => None,
    };
    Ok(match rows.first().map(Vec::as_slice) {
        Some([Val::Int(id), Val::Text(method), Val::Text(url), Val::Text(ctype), Val::Text(body), Val::Text(key), secret, header, Val::Int(attempts), own]) => {
            Some(crate::outbound::Stored {
                id: *id,
                method: method.clone(),
                url: url.clone(),
                ctype: ctype.clone(),
                body: body.clone(),
                key: key.clone(),
                secret: text(secret),
                header: text(header),
                own_headers: text(own),
                attempts: *attempts,
            })
        }
        _ => None,
    })
}

/// Send every stored request that is due, as mail is sent: claimed first, marked sent
/// whoever holds the claim by then, tried again after 1, 4, 16 and 64 minutes. A request the
/// other server refuses outright (a status that is not 5xx, 408, 425 or 429) is not tried again.
fn deliver_http(conn: &mut dyn Conn, dialect: Dialect, state: &mut State) -> Result<(), DbError> {
    use crate::outbound::Delivery;
    while now_ms() >= state.http_after {
        let claim = next_claim(state);
        let Some(r) = claim_http(conn, dialect, now_ms(), &claim)? else { break };
        let host = crate::outbound::host_of_allowing_http(&r.url).unwrap_or_default();
        match crate::outbound::deliver(&r) {
            Delivery::Sent(status) => write(conn, dialect, |c| {
                c.exec(
                    "UPDATE kumi_http SET sent_ms = ?1, status = ?2, error = NULL, claimed_ms = NULL, claimed_by = NULL WHERE id = ?3 AND sent_ms IS NULL",
                    &[Val::Int(now_ms()), Val::Int(status), Val::Int(r.id)],
                )
            })?,
            outcome => {
                let (error, attempts) = match outcome {
                    Delivery::Never(e) => (e, MAX_ATTEMPTS),
                    Delivery::Again(e) => (e, r.attempts + 1),
                    Delivery::Sent(_) => continue,
                };
                let now = now_ms();
                state.http_after = now + MAIL_PAUSE_MS;
                // The host and the outcome, never the path, a header or the body.
                let given_up = if attempts >= MAX_ATTEMPTS { ", given up" } else { "" };
                crate::log::warn("http", &format!("stored request #{} to {host} was not delivered (attempt {}): {error}{given_up}", r.id, r.attempts + 1));
                write(conn, dialect, |c| {
                    c.exec(
                        "UPDATE kumi_http SET attempts = ?1, error = ?2, retry_ms = ?3, claimed_ms = NULL, claimed_by = NULL WHERE id = ?4 AND claimed_by = ?5 AND sent_ms IS NULL",
                        &[Val::Int(attempts), Val::Text(error.clone()), Val::Int(now + mail_backoff_ms(r.attempts)), Val::Int(r.id), claim.as_str().into()],
                    )
                })?
            }
        };
    }
    Ok(())
}

/// A name for the next claim that no other claim has.
fn next_claim(state: &mut State) -> String {
    state.claims += 1;
    format!("{}-{}", state.name, state.claims)
}

/// Do everything that is due. Returns how long to sleep when nothing wakes us sooner.
fn pass(s: &Shared, state: &mut State, mail: Option<Delivery>, http: Option<Delivery>) -> Result<Option<Duration>, String> {
    let mut conn = s.take()?;
    type JobConn = (Box<dyn Conn>, Option<Box<dyn Fn() + Send + Sync>>);
    let mut job_conn: Option<JobConn> = None;
    let dialect = s.backend.dialect();
    let out = (|| -> Result<Option<Duration>, String> {
        if let Some(stuck) = state.stuck.take() {
            // A run that was given up on while it held the write lock: until its script has
            // returned, nothing can be written, so there is nothing to do but look again.
            match stuck.back.try_recv() {
                Err(TryRecvError::Empty) => {
                    state.stuck = Some(stuck);
                    return Ok(Some(Duration::from_secs(1)));
                }
                // Back (its connection ends here), or its thread is gone: the row is free.
                _ => {
                    let counted = fail_job(&mut *conn, dialect, &stuck.job, &stuck.claim, &stuck.error, now_ms()).map_err(|e| e.0)?;
                    crate::calls::record_job(
                        Cow::Owned(stuck.job.script.clone()),
                        Some("timeout".to_string()),
                        job_timeout().as_micros() as i64,
                        now_ms(),
                        None,
                    );
                    if counted {
                        crate::log::script_error(
                            "job",
                            &stuck.job.script,
                            &format!("job #{} failed (attempt {} of {MAX_ATTEMPTS}): {}", stuck.job.id, stuck.job.attempts + 1, stuck.error),
                        );
                    }
                }
            }
        }
        if state.presence.sweep {
            // This process has the lock of the database file: whatever is claimed in it was
            // claimed by a process that is gone.
            let (jobs, mails, requests) = release_left_behind(&mut *conn, now_ms()).map_err(|e| e.0)?;
            state.presence.sweep = false;
            if jobs + mails + requests > 0 {
                let counted = if jobs > 0 { ", and the job it was running counts one failed attempt" } else { "" };
                crate::log::warn(
                    "worker",
                    &format!(
                        "a server that stopped before finishing had taken {jobs} job(s), {mails} message(s) and {requests} stored request(s): they are queued again now{counted}"
                    ),
                );
            }
        }
        if state.scheds.is_none() {
            let scheds = sched::sync(&mut *conn, s.app.jobs, now_ms()).map_err(|e| e.0)?;
            state.next_sched = if scheds.is_empty() { None } else { sched::next_due(&mut *conn).map_err(|e| e.0)? };
            state.scheds = Some(scheds);
        }
        if let Some(send) = mail {
            send(&mut *conn, dialect, state).map_err(|e| e.0)?;
        }
        if let Some(send) = http {
            send(&mut *conn, dialect, state).map_err(|e| e.0)?;
        }
        let mut ran_job = false;
        // What an earlier pass claimed and did not come to (it was cut short): given back,
        // with nothing counted, before anything could take those claims for a dead worker's.
        if !state.batch.is_empty() {
            free_claim(&mut *conn, dialect, &state.batch_claim).map_err(|e| e.0)?;
            state.batch.clear();
        }
        if dialect == Dialect::Postgres {
            warn_if_mixed_builds(&mut *conn, state, now_ms());
        }
        let released = release_stale_jobs(&mut *conn, dialect, now_ms()).map_err(|e| e.0)?;
        if released > 0 {
            crate::log::warn(
                "job",
                &format!("{released} job(s) had been taken by a worker that stopped before finishing; each counts as a failed attempt and is queued again"),
            );
        }
        loop {
            let now = now_ms();
            if let (Some(scheds), Some(due)) = (&state.scheds, state.next_sched)
                && due <= now
            {
                state.next_sched = sched::queue_due(&mut *conn, scheds, now, MAX_ATTEMPTS).map_err(|e| e.0)?.1;
            }
            // The next job of the claim in hand, or a new claim: on SQLite of up to `JOB_BATCH`
            // jobs in one turn of the writers' line, on PostgreSQL of one.
            if state.batch.is_empty() {
                if dialect == Dialect::Sqlite && conn.writers_waiting() {
                    // Let the writer make progress without a five-millisecond
                    // pause on every trip through the queue.
                    std::thread::sleep(Duration::from_millis(1));
                }
                state.batch_claim = next_claim(state);
                state.batch = claim_jobs(&mut *conn, dialect, now_ms(), &state.batch_claim, JOB_BATCH).map_err(|e| e.0)?.into();
            }
            if state.batch.is_empty() {
                break;
            }
            let claim = state.batch_claim.clone();
            // Handle unknown job scripts at the head of the batch first.
            if let Some(claimed) = state.batch.pop_front_if(|front| !s.app.jobs.iter().any(|j| j.script == front.script)) {
                let (id, script) = (claimed.id, claimed.script.as_str());
                defer_unknown_job(&mut *conn, dialect, &claimed, &claim, now_ms()).map_err(|e| e.0)?;
                crate::log::warn(
                    "job",
                    &format!(
                        "job #{id} names the script {script}, which this build does not have. It is left for a build that has it (another release serving this database). If the job was renamed, rename the queued rows in a migration: UPDATE kumi_jobs SET script = '<new name>' WHERE script = '{script}'"
                    ),
                );
                continue;
            }
            // Batch consecutive known jobs into one runner send (and one SQLite transaction with
            // individual retries on rollback) until a schedule comes due. `WRITER_YIELD_SLICE` bounds
            // write-lock hold when HTTP writers wait, and `s.changed` notifies live streams on commit.
            // A job that may wait for another server first goes by itself: a transaction that is
            // open before it starts would keep every other writer waiting for that server too.
            // Check the schedule between jobs in the runner. Switching to
            // single commits half a second early starves the queue on busy servers.
            let sched_soon = state.next_sched.is_some_and(|due| due <= now);
            let max_send = if dialect == Dialect::Sqlite && !sched_soon && state.alone == 0 { JOB_BATCH } else { 1 };
            let mut batch_meta: Vec<(ClaimedJob, &'static str, u64)> = Vec::with_capacity(max_send.min(state.batch.len()));
            let mut items: Vec<JobItem> = Vec::with_capacity(max_send.min(state.batch.len()));
            while items.len() < max_send {
                let Some(front) = state.batch.front() else { break };
                let Some(job) = s.app.jobs.iter().find(|j| j.script == front.script) else { break };
                if job.late && !items.is_empty() {
                    break;
                }
                let claimed = state.batch.pop_front().unwrap();
                let seed = crate::server::call_seed();
                items.push(JobItem {
                    run: job.run,
                    script: job.script,
                    id: claimed.id,
                    payload: claimed.payload.clone(),
                    seed,
                    attempt: claimed.attempts + 1,
                    step: claimed.step.clone(),
                    dedupe_key: claimed.dedupe_key.clone(),
                    max_attempts: claimed.max_attempts,
                    conc_key: claimed.conc_key.clone(),
                    conc_limit: claimed.conc_limit,
                });
                batch_meta.push((claimed, job.script, seed));
                if job.late {
                    break;
                }
            }
            state.alone = state.alone.saturating_sub(items.len());
            let (jconn, stop) = match job_conn.take() {
                Some(pair) => pair,
                None => match s.take() {
                    Ok(c) => {
                        let stop = c.interrupter();
                        if let Some(runner) = &state.runner {
                            runner.session.store(0, Ordering::Relaxed);
                        }
                        (c, stop)
                    }
                    Err(e) => {
                        state.batch.clear();
                        free_claim(&mut *conn, dialect, &claim).map_err(|e| e.0)?;
                        return Err(e);
                    }
                },
            };
            if state.runner.is_none() {
                match Runner::spawn() {
                    Ok(r) => state.runner = Some(r),
                    Err(e) => {
                        s.put(jconn);
                        state.batch.clear();
                        free_claim(&mut *conn, dialect, &claim).map_err(|e| e.0)?;
                        return Err(e);
                    }
                }
            }
            // Sample a busy worker at most once a second. A failure still
            // gets a fresh reading, even between samples.
            let sample = state.last_sample.is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
            let rss_before = if sample {
                state.last_sample = Some(Instant::now());
                process_rss_mb()
            } else {
                None
            };
            let mut task = {
                let runner = state.runner.as_ref().unwrap();
                let first_limit_ms = batch_meta
                    .first()
                    .and_then(|(_, script, _)| policy_of(script).timeout_secs)
                    .map(Duration::from_secs)
                    .unwrap_or_else(job_timeout)
                    .as_millis() as u64;
                runner.watch.store(RUNNING, Ordering::SeqCst);
                runner.current_limit_ms.store(first_limit_ms.max(1), Ordering::Release);
                runner.started_mono_ms.store(crate::server::mono_ms().max(1), Ordering::Release);
                runner.current_idx.store(0, Ordering::Release);
                BatchTask {
                    next_sched: state.next_sched,
                    conn: jconn,
                    dialect,
                    claim: claim.clone(),
                    items,
                    watch: runner.watch.clone(),
                    session: runner.session.clone(),
                    started_mono_ms: runner.started_mono_ms.clone(),
                    current_limit_ms: runner.current_limit_ms.clone(),
                    current_idx: runner.current_idx.clone(),
                }
            };
            if let Err(err) = state.runner.as_ref().unwrap().send.send(task) {
                task = err.0;
                state.runner = None;
                let r = match Runner::spawn() {
                    Ok(r) => r,
                    Err(e) => {
                        s.put(task.conn);
                        state.batch.clear();
                        free_claim(&mut *conn, dialect, &claim).map_err(|e| e.0)?;
                        return Err(e);
                    }
                };
                task.watch = r.watch.clone();
                task.session = r.session.clone();
                task.started_mono_ms = r.started_mono_ms.clone();
                task.current_limit_ms = r.current_limit_ms.clone();
                task.current_idx = r.current_idx.clone();
                let first_limit_ms = batch_meta
                    .first()
                    .and_then(|(_, script, _)| policy_of(script).timeout_secs)
                    .map(Duration::from_secs)
                    .unwrap_or_else(job_timeout)
                    .as_millis() as u64;
                r.current_limit_ms.store(first_limit_ms.max(1), Ordering::Release);
                r.started_mono_ms.store(crate::server::mono_ms().max(1), Ordering::Release);
                if r.send.send(task).is_err() {
                    state.batch.clear();
                    free_claim(&mut *conn, dialect, &claim).map_err(|e| e.0)?;
                    return Err("the job's thread ended before taking the job".to_string());
                }
                state.runner = Some(r);
            }
            let runner = state.runner.as_ref().unwrap();
            let came = loop {
                let started_at = runner.started_mono_ms.load(Ordering::Acquire);
                let limit_ms = runner.current_limit_ms.load(Ordering::Acquire).max(1);
                let now_mono = crate::server::mono_ms().max(1);
                let elapsed = if started_at > 0 { now_mono.saturating_sub(started_at) } else { 0 };
                let wait_for = Duration::from_millis(limit_ms.saturating_sub(elapsed));
                match runner.back.recv_timeout(wait_for) {
                    Ok(ran) => break Some(ran),
                    Err(RecvTimeoutError::Disconnected) => break None,
                    Err(RecvTimeoutError::Timeout) => {
                        let started_at = runner.started_mono_ms.load(Ordering::Acquire);
                        let limit_ms = runner.current_limit_ms.load(Ordering::Acquire).max(1);
                        let now_mono = crate::server::mono_ms().max(1);
                        if started_at > 0 && now_mono.saturating_sub(started_at) < limit_ms {
                            continue;
                        }
                        if give_up(&runner.watch) {
                            break None;
                        }
                        break runner.back.recv().ok();
                    }
                }
            };
            let limit = Duration::from_millis(runner.current_limit_ms.load(Ordering::Acquire).max(1));
            match came {
                Some(mut ran) => {
                    s.changed(&ran.conn.take_topics());
                    if ran.broken {
                        state.alone = batch_meta.len();
                    }
                    if !ran.conn.broken() {
                        job_conn = Some((ran.conn, stop));
                    } else {
                        runner.session.store(0, Ordering::Relaxed);
                    }
                    let rss_after = rss_before.and_then(|_| process_rss_mb());
                    let done_count = ran.outcomes.len();
                    for outcome in ran.outcomes {
                        let (claimed, script, seed) = &batch_meta[outcome.idx];
                        let id = claimed.id;
                        let mut lost = outcome.lost;
                        if let Err((_, e)) = &outcome.result {
                            lost = lost || !fail_job(&mut *conn, dialect, claimed, &claim, e, now_ms()).map_err(|e| e.0)?;
                        }
                        let name: Cow<'static, str> = Cow::Borrowed(script);
                        if lost {
                            crate::log::warn(
                                "job",
                                &format!(
                                    "job #{id} ({name}) was no longer this worker's when its run ended (taken over by another worker, or deleted); the run was dropped and is not counted"
                                ),
                            );
                        } else {
                            crate::calls::record_job(
                                name,
                                outcome.result.as_ref().err().map(|(code, _)| code.clone()),
                                outcome.micros,
                                outcome.now,
                                Some((*seed, id, &claimed.payload)),
                            );
                            if let Err((code, e)) = &outcome.result {
                                let max_att = claimed.max_attempts.unwrap_or_else(|| policy_of(script).max_attempts);
                                let attempt = claimed.attempts + 1;
                                let rss_suffix = format_rss_suffix(rss_after.or_else(process_rss_mb));
                                let final_fail = attempt >= max_att;
                                let gave_up = if final_fail { ", giving up" } else { "" };
                                crate::log::script_error(
                                    "job",
                                    script,
                                    &format!("job #{id} failed (attempt {attempt} of {max_att}{gave_up}): {e}{rss_suffix}"),
                                );
                                if final_fail || code == "panic" {
                                    crate::errors::report(crate::errors::Event {
                                        kind: "job",
                                        script: script.to_string(),
                                        route: None,
                                        code: code.clone(),
                                        message: e.clone(),
                                        status: None,
                                        call_id: None,
                                        job_id: Some(id),
                                        attempt: Some(attempt),
                                        at_ms: outcome.now,
                                    });
                                }
                            } else if let Some((cur, peak)) = rss_after {
                                let delta = cur.saturating_sub(rss_before.map_or(cur, |(b, _)| b));
                                if cur >= 128 || delta >= 32 {
                                    crate::log::info(
                                        "job",
                                        &format!(
                                            "job #{id} ({script}) finished in {} ms (rss {cur} MB, delta +{delta} MB, peak {peak} MB)",
                                            outcome.micros / 1000
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    // If the batch stopped early on an error/lost claim, put remaining claimed jobs back in front.
                    if done_count < batch_meta.len() {
                        for (claimed, _, _) in batch_meta.into_iter().skip(done_count).rev() {
                            state.batch.push_front(claimed);
                        }
                    }
                }
                None => {
                    let runner = state.runner.take().unwrap();
                    drop(runner.send);
                    let cur_idx = runner.current_idx.load(Ordering::Acquire).min(batch_meta.len().saturating_sub(1));
                    let (claimed, script, seed) = &batch_meta[cur_idx];
                    let id = claimed.id;
                    let result: Result<(), (String, String)> = if !matches!(runner.watch.load(Ordering::SeqCst), GIVEN_UP) {
                        Err(("panic".to_string(), "the job's thread ended without a result".to_string()))
                    } else {
                        let error = format!(
                            "still running after {} s (KUMI_JOB_TIMEOUT), so it was given up on: nothing it did is committed, and this counts as a failed attempt",
                            limit.as_secs()
                        );
                        match (dialect, runner.session.load(Ordering::SeqCst)) {
                            (Dialect::Postgres, pid) if pid != 0 => {
                                let _ = conn.query("SELECT pg_terminate_backend(?1::int)", &[Val::Int(pid)]);
                            }
                            _ => {
                                if let Some(stop) = &stop {
                                    stop();
                                }
                                let returned = runner.back.recv_timeout(Duration::from_secs(3)).map(|ran| s.put(ran.conn));
                                if returned.is_err() {
                                    crate::log::script_error(
                                        "job",
                                        script,
                                        &format!(
                                            "job #{id} is {error}. Its script has not returned, and until it does its transaction holds the database's write lock: nothing else can be written"
                                        ),
                                    );
                                    state.stuck =
                                        Some(Stuck { back: runner.back, job: claimed.clone(), claim: claim.clone(), error: format!("timeout: {error}") });
                                    return Ok(Some(Duration::from_secs(1)));
                                }
                            }
                        }
                        Err(("timeout".to_string(), format!("timeout: {error}")))
                    };
                    if let Err((_, e)) = &result {
                        let lost = !fail_job(&mut *conn, dialect, claimed, &claim, e, now_ms()).map_err(|e| e.0)?;
                        let name: Cow<'static, str> = Cow::Borrowed(script);
                        if lost {
                            crate::log::warn(
                                "job",
                                &format!(
                                    "job #{id} ({name}) was no longer this worker's when its run ended (taken over by another worker, or deleted); the run was dropped and is not counted"
                                ),
                            );
                        } else {
                            crate::calls::record_job(
                                name,
                                result.as_ref().err().map(|(code, _)| code.clone()),
                                limit.as_micros() as i64,
                                now,
                                Some((*seed, id, &claimed.payload)),
                            );
                            let max_att = claimed.max_attempts.unwrap_or_else(|| policy_of(script).max_attempts);
                            let attempt = claimed.attempts + 1;
                            let gave_up = if attempt >= max_att { ", giving up" } else { "" };
                            let rss_suffix = format_rss_suffix(process_rss_mb());
                            crate::log::script_error("job", script, &format!("job #{id} failed (attempt {attempt} of {max_att}{gave_up}): {e}{rss_suffix}"));
                            crate::errors::report(crate::errors::Event {
                                kind: "job",
                                script: script.to_string(),
                                route: None,
                                code: result.as_ref().err().map_or_else(|| "error".to_string(), |(c, _)| c.clone()),
                                message: e.clone(),
                                status: None,
                                call_id: None,
                                job_id: Some(id),
                                attempt: Some(attempt),
                                at_ms: now,
                            });
                        }
                    }
                    // In a batched SQLite transaction (`len > 1`), the outer tx was rolled back
                    // rather than committed, so every job other than `cur_idx` stays uncommitted
                    // and goes back to the front of `state.batch`.
                    let batched = dialect == Dialect::Sqlite && batch_meta.len() > 1;
                    for (idx, (c, _, _)) in batch_meta.into_iter().enumerate().rev() {
                        if idx > cur_idx || (batched && idx < cur_idx) {
                            state.batch.push_front(c);
                        }
                    }
                }
            }
            let topics = conn.take_topics();
            s.changed(&topics);
            ran_job = true;
        }
        let calls = crate::calls::recorder();
        if let Some(log) = calls {
            // A failed write keeps the calls for another try; it must not stop mail and jobs.
            if let Err(e) = log.flush(&mut *conn) {
                crate::log::error("calls", &format!("the call log could not be written, trying again shortly: {e}"));
            }
        }
        // Recorded input is kept for `KUMI_RECORD_DAYS` and no longer: looked at when the
        // server starts (whatever it records now, an earlier run may have recorded), and
        // then every ten minutes while it records.
        {
            static SWEPT_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
            let (recording, last, at) = (crate::replay::limits(), SWEPT_MS.load(Ordering::Relaxed), now_ms());
            if last == 0 || (recording.mode != crate::replay::Mode::Off && at - last >= 600_000) {
                SWEPT_MS.store(at, Ordering::Relaxed);
                if let Err(e) = crate::replay::sweep(&mut *conn, at - recording.days.saturating_mul(86_400_000)) {
                    crate::log::error("calls", &format!("recorded input past its days could not be removed, trying again later: {e}"));
                }
            }
        }
        // Finished jobs, sent mail and sent outbound HTTP rows are kept for `KUMI_RETAIN_DAYS`
        // (default 30; 0 keeps them forever): swept at start and then every hour so tables stay bounded.
        {
            static RETAIN_SWEPT_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
            let days = retain_days();
            if days > 0 {
                let (last, at) = (RETAIN_SWEPT_MS.load(Ordering::Relaxed), now_ms());
                if last == 0 || at - last >= 3_600_000 {
                    RETAIN_SWEPT_MS.store(at, Ordering::Relaxed);
                    let cutoff = at.saturating_sub(days.saturating_mul(86_400_000));
                    if let Err(e) = sweep_finished(&mut *conn, dialect, cutoff) {
                        crate::log::error("worker", &format!("finished queue rows past KUMI_RETAIN_DAYS could not be removed, trying again later: {e}"));
                    }
                }
            }
        }
        if ran_job {
            // A job may have stored mail or more jobs: go round again.
            return Ok(Some(Duration::ZERO));
        }
        let now = now_ms();
        if release_stale_jobs(&mut *conn, dialect, now).map_err(|e| e.0)? > 0 {
            return Ok(Some(Duration::ZERO));
        }
        let until = |at: i64| Duration::from_millis((at - now).max(0) as u64);
        let sooner = |wait: Option<Duration>, other: Option<Duration>| match (wait, other) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let int = |v: Option<&Val>| match v {
            Some(Val::Int(n)) => Some(*n),
            _ => None,
        };
        // Jobs: the next one nobody has claimed, and the oldest claim, which may be a dead worker's.
        let jobs = conn
            .query(
                "SELECT MIN(CASE WHEN claimed_ms IS NULL THEN run_at_ms END), MIN(claimed_ms) FROM kumi_jobs WHERE done_ms IS NULL AND attempts < COALESCE(max_attempts, ?1)",
                &[Val::Int(MAX_ATTEMPTS)],
            )
            .map_err(|e| e.0)?;
        let row = jobs.first();
        let mut wait = int(row.and_then(|r| r.first())).map(until);
        // A claim that is already stale and was not released just now belongs to a run in
        // another process that holds its row (PostgreSQL only): when that run ends cannot be
        // known from here, so look again shortly, for as long as it runs.
        // On PostgreSQL a standing claim is another worker's, and when that worker goes its
        // claims are free at once: look again shortly, for as long as a claim stands.
        let look = |claimed: i64, stands: i64| if dialect == Dialect::Postgres { now + CLAIM_LOOK_MS } else { claimed + stands };
        wait = sooner(
            wait,
            int(row.and_then(|r| r.get(1)))
                .map(|claimed| until(if claimed + JOB_CLAIM_MS > now { look(claimed, JOB_CLAIM_MS) } else { look(now, JOB_CLAIM_MS / 3) })),
        );
        // Mail: the next message that is free, no sooner than the pause after a failure, and the oldest claim.
        if mail.is_some() {
            let mail = conn
                .query(
                    "SELECT MIN(CASE WHEN claimed_ms IS NOT NULL THEN NULL WHEN attempts = 0 OR retry_ms IS NULL THEN 0 ELSE retry_ms END), MIN(claimed_ms) FROM kumi_outbox WHERE sent_ms IS NULL AND attempts < ?1",
                    &[Val::Int(MAX_ATTEMPTS)],
                )
                .map_err(|e| e.0)?;
            let row = mail.first();
            wait = sooner(wait, int(row.and_then(|r| r.first())).map(|at| until(at.max(state.mail_after))));
            wait = sooner(wait, int(row.and_then(|r| r.get(1))).map(|claimed| until(look(claimed, MAIL_CLAIM_MS).max(state.mail_after))));
        }
        // Stored requests to other servers: the same two times.
        if http.is_some() {
            let http = conn
                .query(
                    "SELECT MIN(CASE WHEN claimed_ms IS NOT NULL THEN NULL WHEN attempts = 0 OR retry_ms IS NULL THEN 0 ELSE retry_ms END), MIN(claimed_ms) FROM kumi_http WHERE sent_ms IS NULL AND attempts < ?1",
                    &[Val::Int(MAX_ATTEMPTS)],
                )
                .map_err(|e| e.0)?;
            let row = http.first();
            wait = sooner(wait, int(row.and_then(|r| r.first())).map(|at| until(at.max(state.http_after))));
            wait = sooner(wait, int(row.and_then(|r| r.get(1))).map(|claimed| until(look(claimed, MAIL_CLAIM_MS).max(state.http_after))));
        }
        wait = sooner(wait, state.next_sched.map(until));
        wait = sooner(wait, calls.and_then(|log| log.due_in()));
        if dialect == Dialect::Postgres {
            wait = sooner(wait, Some(LOOK_AGAIN));
        }
        Ok(wait)
    })();
    s.put(conn);
    if let Some((c, _)) = job_conn {
        s.put(c);
    }
    out
}

/// How the mail settings are checked at start, in an app that sends mail.
static USES_MAIL: std::sync::OnceLock<fn(bool) -> Result<(), String>> = std::sync::OnceLock::new();

/// Record at startup that this app declares at least one `[effects] mail = true` script.
pub fn declare_uses_mail() {
    let _ = USES_MAIL.set(mail_config_for);
}

/// `mail_config_for` at a server's start. A release of an app that sends no mail carries
/// neither the check nor what it knows of SMTP: its settings for mail are nobody's.
pub fn check_mail(dev: bool) -> Result<(), String> {
    match USES_MAIL.get() {
        Some(check) => check(dev),
        None if cfg!(kumi_split_cold) => Ok(()),
        None => mail_config_for(dev),
    }
}

/// Whether mail can be delivered as configured: `KUMI_MAIL` names a known way, and what
/// that way needs is set. Checked at start, so that a mistake is not first met by a message
/// that fails to go out.
pub fn mail_config() -> Result<(), String> {
    mail_config_for(true)
}

/// Same as `mail_config`, plus in non-dev mode emits a startup warning when an app that sends
/// mail is started with `KUMI_MAIL` unset (since the default `log` prints mail, including
/// sign-in/reset links, to stdout). Setting `KUMI_MAIL=log` explicitly silences the warning.
pub fn mail_config_for(dev: bool) -> Result<(), String> {
    let explicit = crate::run::env_kumi("KUMI_MAIL");
    if !dev && explicit.is_none() && USES_MAIL.get().is_some() {
        crate::log::warn(
            "start",
            "KUMI_MAIL is not set: outgoing mail (including sign-in and reset links) will be printed to stdout. Set KUMI_MAIL=smtp, KUMI_MAIL=webhook or KUMI_MAIL=resend for delivery, or KUMI_MAIL=log to silence this warning.",
        );
    }
    match explicit.unwrap_or_else(|| "log".into()).as_str() {
        "log" => Ok(()),
        "webhook" => {
            let url = crate::run::env_kumi("KUMI_MAIL_WEBHOOK_URL").unwrap_or_default();
            let from = crate::run::env_kumi("KUMI_MAIL_FROM").unwrap_or_default();
            let mut missing: Vec<&str> = Vec::new();
            if url.is_empty() {
                missing.push("KUMI_MAIL_WEBHOOK_URL");
            }
            if from.is_empty() {
                missing.push("KUMI_MAIL_FROM");
            }
            if !missing.is_empty() {
                return Err(format!(
                    "KUMI_MAIL=webhook needs {} set: mail could not be delivered. Set {}, or KUMI_MAIL=log to print mail instead.",
                    missing.join(" and "),
                    if missing.len() == 1 { "it" } else { "them" }
                ));
            }
            validate_mail_webhook_url(&url)?;
            if let Some(tok) = crate::run::env_kumi("KUMI_MAIL_WEBHOOK_TOKEN")
                && tok.chars().any(char::is_control)
            {
                return Err("KUMI_MAIL_WEBHOOK_TOKEN must not contain control characters".into());
            }
            Ok(())
        }
        "resend" => {
            let mut missing: Vec<&str> = Vec::new();
            if std::env::var("RESEND_API_KEY").is_err_and(|_| true) || std::env::var("RESEND_API_KEY").is_ok_and(|x| x.is_empty()) {
                missing.push("RESEND_API_KEY");
            }
            if crate::run::env_kumi("KUMI_MAIL_FROM").is_none_or(|x| x.is_empty()) {
                missing.push("KUMI_MAIL_FROM");
            }
            if missing.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "KUMI_MAIL=resend needs {} set: mail could not be delivered. Set {}, or KUMI_MAIL=log to print mail instead.",
                    missing.join(" and "),
                    if missing.len() == 1 { "it" } else { "them" }
                ))
            }
        }
        "smtp" => {
            let mut missing: Vec<&str> = Vec::new();
            if crate::run::env_kumi("KUMI_SMTP").is_none_or(|x| x.is_empty()) {
                missing.push("KUMI_SMTP");
            }
            if crate::run::env_kumi("KUMI_MAIL_FROM").is_none_or(|x| x.is_empty()) {
                missing.push("KUMI_MAIL_FROM");
            }
            if !missing.is_empty() {
                return Err(format!(
                    "KUMI_MAIL=smtp needs {} set: mail could not be delivered. Set KUMI_SMTP to the `host:port` of the SMTP server and KUMI_MAIL_FROM to the sender's address, or KUMI_MAIL=log to print mail instead.",
                    missing.join(" and ")
                ));
            }
            crate::smtp::parse_addr(&crate::run::env_kumi("KUMI_SMTP").unwrap_or_default())?;
            crate::smtp::Options::from_env().map(|_| ())
        }
        other => Err(format!(
            "KUMI_MAIL={other} is not a way to deliver mail this server knows. Use `log` (print each message, the default), `smtp`, `webhook` or `resend`."
        )),
    }
}

/// Validate `KUMI_MAIL_WEBHOOK_URL`: HTTPS with a host, or loopback HTTP (`127.0.0.1`,
/// `localhost`, `[::1]`) for local relays and tests. Rejects control characters and whitespace.
fn validate_mail_webhook_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("KUMI_MAIL_WEBHOOK_URL must be an https:// URL (or loopback http://) with no whitespace or control characters".into());
    }
    if let Some(rest) = url.strip_prefix("https://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host_only = host.rsplit_once('@').map_or(host, |(_, h)| h);
        if host_only.is_empty() || host_only.starts_with(':') {
            return Err(format!("KUMI_MAIL_WEBHOOK_URL `{url}` has no host"));
        }
        return Ok(());
    }
    if let Some(rest) = url.strip_prefix("http://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let is_loopback = authority == "127.0.0.1"
            || authority.starts_with("127.0.0.1:")
            || authority.eq_ignore_ascii_case("localhost")
            || authority.len() > 10 && authority[..10].eq_ignore_ascii_case("localhost:")
            || authority == "[::1]"
            || authority.starts_with("[::1]:");
        if is_loopback {
            return Ok(());
        }
        return Err(format!("KUMI_MAIL_WEBHOOK_URL `{url}` must use https:// for non-loopback hosts"));
    }
    Err(format!("KUMI_MAIL_WEBHOOK_URL `{url}` must start with https:// (or loopback http://)"))
}

fn deliver_http_json(url: &str, label: &str, payload: &str, bearer: Option<&str>, idem_key: Option<&str>) -> Result<Option<String>, String> {
    let auth = bearer.filter(|t| !t.is_empty()).map(|t| format!("Bearer {t}"));
    let mut extra = Vec::new();
    if let Some(k) = idem_key.map(str::trim).filter(|k| !k.is_empty() && !k.chars().any(char::is_control)) {
        extra.push(("idempotency-key".to_string(), k.to_string()));
    }
    let answer = crate::outbound::post_json_raw(url, payload, auth.as_deref().map(|a| ("authorization", a)), &extra, Duration::from_secs(20))
        .map_err(|e| format!("{label}: {e}"))?;
    if answer.ok() {
        let id = json::parse(&answer.body).ok().and_then(|j| j.get("id").and_then(json::Json::as_str).map(str::to_string));
        Ok(id)
    } else {
        Err(format!("{label}: status {}: {}", answer.status, answer.body.trim()))
    }
}

/// `KUMI_MAIL=log` (default) prints the message; `KUMI_MAIL=smtp` hands it to the SMTP
/// server at `KUMI_SMTP` from `KUMI_MAIL_FROM` (see `smtp.rs`); `KUMI_MAIL=webhook` POSTs JSON
/// to `KUMI_MAIL_WEBHOOK_URL` (optional Bearer `KUMI_MAIL_WEBHOOK_TOKEN`); `KUMI_MAIL=resend`
/// posts to Resend with `RESEND_API_KEY` and `KUMI_MAIL_FROM`, all over the built-in TLS client.
/// The way out for the messages of one pass. By SMTP they share a connection, opened at the
/// first message and closed when the pass is over (`smtp::Connection`).
#[derive(Default)]
struct Mailer {
    smtp: Option<crate::smtp::Connection>,
}

/// Resolve the effective `From` header for an outbound mail, enforcing that any per-message
/// `Mail::from(...)` override shares the `@domain` of `KUMI_MAIL_FROM` so scripts cannot spoof
/// another domain.
fn effective_from(default_from: &str, override_from: Option<&str>) -> Result<String, String> {
    let Some(ov) = override_from.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_from.to_string());
    };
    let (_, base_addr) = crate::smtp::split_mailbox("KUMI_MAIL_FROM", default_from)?;
    let (_, ov_addr) = crate::smtp::split_mailbox("mail.from", ov)?;
    let base_domain = base_addr.rsplit_once('@').map(|(_, d)| d.to_ascii_lowercase()).unwrap_or_default();
    let ov_domain = ov_addr.rsplit_once('@').map(|(_, d)| d.to_ascii_lowercase()).unwrap_or_default();
    if base_domain.is_empty() || base_domain != ov_domain {
        return Err(format!("mail: per-message from `{ov}` uses domain `{ov_domain}`, which does not match KUMI_MAIL_FROM domain `{base_domain}`"));
    }
    Ok(ov.to_string())
}

impl Mailer {
    fn deliver(&mut self, m: &ClaimedMail) -> Result<Option<String>, String> {
        let mode = crate::run::env_kumi("KUMI_MAIL").unwrap_or_else(|| "log".into());
        if mode == "smtp" {
            let default_from = crate::run::env_kumi("KUMI_MAIL_FROM").ok_or_else(|| "KUMI_MAIL_FROM is not set".to_string())?;
            let from = effective_from(&default_from, m.from_addr.as_deref())?;
            if self.smtp.is_none() {
                let (host, port) = crate::smtp::parse_addr(&crate::run::env_kumi("KUMI_SMTP").unwrap_or_default())?;
                let opts = crate::smtp::Options::from_env()?;
                self.smtp = Some(crate::smtp::Connection::with_options(&host, port, opts));
            }
            let connection = self.smtp.as_mut().expect("opened above");
            return connection
                .send_full(
                    &crate::smtp::Letter { from: &from, to: &m.to, subject: &m.subject, text: &m.body },
                    m.html.as_deref(),
                    m.reply_to.as_deref(),
                    m.list_unsubscribe.as_deref(),
                    now_ms(),
                    crate::run::fresh_seed(),
                )
                .map(|()| None);
        }
        deliver_other(&mode, m)
    }
}

/// Every way of delivering but SMTP: one message, nothing kept between two.
fn deliver_other(mode: &str, m: &ClaimedMail) -> Result<Option<String>, String> {
    let mut msg = String::from("{\"to\":");
    json::str_into(&mut msg, &m.to);
    msg.push_str(",\"subject\":");
    json::str_into(&mut msg, &m.subject);
    msg.push_str(",\"text\":");
    json::str_into(&mut msg, &m.body);
    if let Some(h) = m.html.as_deref() {
        msg.push_str(",\"html\":");
        json::str_into(&mut msg, h);
    }
    if let Some(r) = m.reply_to.as_deref() {
        msg.push_str(",\"reply_to\":");
        json::str_into(&mut msg, r);
    }
    if let Some(u) = m.list_unsubscribe.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        let val = if u.starts_with('<') { u.to_string() } else { format!("<{u}>") };
        msg.push_str(",\"headers\":{\"List-Unsubscribe\":");
        json::str_into(&mut msg, &val);
        if val.contains("https://") {
            msg.push_str(",\"List-Unsubscribe-Post\":\"List-Unsubscribe=One-Click\"");
        }
        msg.push('}');
    }
    if let Some(tags) = m.tags.as_deref().filter(|t| t.starts_with('[') && t.ends_with(']')) {
        msg.push_str(",\"tags\":");
        msg.push_str(tags);
    }
    match mode {
        "log" => {
            if let Some(f) = m.from_addr.as_deref().filter(|s| !s.is_empty()) {
                msg.push_str(",\"from\":");
                json::str_into(&mut msg, f);
            }
            if let Some(k) = m.idem_key.as_deref().filter(|s| !s.is_empty()) {
                msg.push_str(",\"idempotency_key\":");
                json::str_into(&mut msg, k);
            }
            // Not println!: a closed stdout must not take the worker down.
            let _ = writeln!(std::io::stdout(), "{{\"mail\":{msg}}}}}");
            Ok(None)
        }
        "webhook" => {
            let url = crate::run::env_kumi("KUMI_MAIL_WEBHOOK_URL").ok_or_else(|| "KUMI_MAIL_WEBHOOK_URL is not set".to_string())?;
            validate_mail_webhook_url(&url)?;
            let token = crate::run::env_kumi("KUMI_MAIL_WEBHOOK_TOKEN");
            let default_from = crate::run::env_kumi("KUMI_MAIL_FROM").ok_or_else(|| "KUMI_MAIL_FROM is not set".to_string())?;
            let from = effective_from(&default_from, m.from_addr.as_deref())?;
            msg.push_str(",\"from\":");
            json::str_into(&mut msg, &from);
            msg.push('}');
            deliver_http_json(&url, "mail-webhook", &msg, token.as_deref(), m.idem_key.as_deref())
        }
        "resend" => {
            let key = std::env::var("RESEND_API_KEY").map_err(|_| "RESEND_API_KEY is not set".to_string())?;
            let default_from = crate::run::env_kumi("KUMI_MAIL_FROM").ok_or_else(|| "KUMI_MAIL_FROM is not set".to_string())?;
            let from = effective_from(&default_from, m.from_addr.as_deref())?;
            msg.push_str(",\"from\":");
            json::str_into(&mut msg, &from);
            msg.push('}');
            deliver_http_json("https://api.resend.com/emails", "resend", &msg, Some(&key), m.idem_key.as_deref())
        }
        other => Err(format!("unknown KUMI_MAIL mode {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{Effects, NOT_WAITING, finish};
    use crate::sqlite::Sqlite;

    const D: Dialect = Dialect::Sqlite;

    fn db() -> Sqlite {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(D)).unwrap();
        c
    }

    fn job(c: &mut Sqlite, script: &str, run_at: i64) -> i64 {
        c.insert("INSERT INTO kumi_jobs (script, payload, run_at_ms) VALUES (?1, '{}', ?2)", &[script.into(), Val::Int(run_at)]).unwrap()
    }

    fn int(c: &mut Sqlite, sql: &str) -> i64 {
        match c.query(sql, &[]).unwrap().first().and_then(|r| r.first()) {
            Some(Val::Int(n)) => *n,
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[test]
    fn a_job_is_claimed_by_one_claim_at_a_time() {
        let mut c = db();
        let (later, first, second) = (job(&mut c, "a/later", 9000), job(&mut c, "a/first", 10), job(&mut c, "a/second", 20));
        // The oldest that is due, then the next; one that is not due yet is left.
        let one = claim_job(&mut c, D, 100, "w-1").unwrap().unwrap();
        assert_eq!((one.id, one.script.as_str(), one.attempts), (first, "a/first", 0));
        let two = claim_job(&mut c, D, 100, "w-2").unwrap().unwrap();
        assert_eq!(two.id, second);
        assert_eq!(claim_job(&mut c, D, 100, "w-3").unwrap(), None);
        assert_eq!(int(&mut c, &format!("SELECT COUNT(*) FROM kumi_jobs WHERE id = {later} AND claimed_by IS NULL")), 1);
        // A failure gives the claim up, counts the attempt and says when to try again.
        assert!(fail_job(&mut c, D, &one, "w-1", "internal: disk full", 100).unwrap());
        assert_eq!(
            c.query("SELECT attempts, error, run_at_ms, claimed_by FROM kumi_jobs WHERE id = ?1", &[Val::Int(first)]).unwrap(),
            vec![vec![Val::Int(1), Val::Text("internal: disk full".into()), Val::Int(100 + 1000), Val::Null]]
        );
        // Not by a claim that is not the row's: nothing is counted twice.
        assert!(!fail_job(&mut c, D, &two, "someone-else", "x", 100).unwrap());
        assert_eq!(int(&mut c, &format!("SELECT attempts FROM kumi_jobs WHERE id = {second}")), 0);
        // Tried again when its time has come, with the failures it has had.
        assert_eq!(claim_job(&mut c, D, 1099, "w-4").unwrap(), None);
        assert_eq!(claim_job(&mut c, D, 1100, "w-4").unwrap().map(|j| (j.id, j.attempts)), Some((first, 1)));
    }

    #[test]
    fn a_run_takes_its_row_first_and_finish_marks_exactly_that_row() {
        let mut c = db();
        c.batch("CREATE TABLE work (id INTEGER PRIMARY KEY)").unwrap();
        let id = job(&mut c, "a/job", 0);
        let claimed = claim_job(&mut c, D, 5, "w-1").unwrap().unwrap();
        // The run: begin (which takes the row), the script's write, finish.
        {
            let mut on = Claimed::new(&mut c, id, "w-1");
            // Whatever the script declared, a job's transaction is a write transaction.
            on.begin(false).unwrap();
            on.exec("INSERT INTO work (id) VALUES (1)", &[]).unwrap();
            finish(
                &mut Env { conn: &mut on, now_ms: 9, seed: 1, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
                &Effects::default(),
            )
            .unwrap();
            assert!(!on.lost);
        }
        assert_eq!(c.query("SELECT done_ms, claimed_ms, claimed_by FROM kumi_jobs", &[]).unwrap(), vec![vec![Val::Int(9), Val::Null, Val::Null]]);
        // Finishing it a second time marks nothing, and that is an error which is not retryable:
        // whoever ran the job again must roll back.
        c.begin(true).unwrap();
        c.exec("INSERT INTO work (id) VALUES (2)", &[]).unwrap();
        let e = finish(
            &mut Env { conn: &mut c, now_ms: 10, seed: 2, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
            &Effects::default(),
        )
        .unwrap_err();
        assert!(e.0.starts_with(NOT_WAITING) && !crate::postgres::rerun(&e), "{e}");
        c.rollback().unwrap();
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM work"), 1);
        // A failure reported for a job that is done counts nothing.
        assert!(!fail_job(&mut c, D, &claimed, "w-1", "late", 11).unwrap());
        assert_eq!(int(&mut c, "SELECT attempts FROM kumi_jobs"), 0);
    }

    #[test]
    fn a_job_of_another_release_is_left_alone_and_not_counted() {
        let mut c = db();
        let id = job(&mut c, "new/script", 0);
        let claimed = claim_job(&mut c, D, 100, "w-1").unwrap().unwrap();
        defer_unknown_job(&mut c, D, &claimed, "w-1", 100).unwrap();
        let row = c.query("SELECT attempts, claimed_by, run_at_ms FROM kumi_jobs WHERE id = ?1", &[Val::Int(id)]).unwrap();
        assert_eq!(row, vec![vec![Val::Int(0), Val::Null, Val::Int(100 + UNKNOWN_JOB_MS)]]);
        assert!(c.query("SELECT error FROM kumi_jobs", &[]).unwrap()[0][0] != Val::Null);
        // Not looked at again for a minute; then any worker may take it, with nothing counted against it.
        assert_eq!(claim_job(&mut c, D, 100 + UNKNOWN_JOB_MS - 1, "w-2").unwrap(), None);
        assert_eq!(claim_job(&mut c, D, 100 + UNKNOWN_JOB_MS, "w-2").unwrap().map(|j| j.attempts), Some(0));
    }

    /// A connection whose next `n` statements are stopped as PostgreSQL stops one that collided.
    struct Colliding<'a>(&'a mut Sqlite, u32);

    impl Conn for Colliding<'_> {
        fn begin(&mut self, write: bool) -> Result<(), DbError> {
            self.0.begin(write)
        }
        fn commit(&mut self) -> Result<(), DbError> {
            self.0.commit()
        }
        fn rollback(&mut self) -> Result<(), DbError> {
            self.0.rollback()
        }
        fn exec(&mut self, sql: &str, args: &[Val]) -> Result<u64, DbError> {
            if self.1 > 0 {
                self.1 -= 1;
                return Err(DbError("SQLSTATE 40001: could not serialize access due to read/write dependencies among transactions".into()));
            }
            self.0.exec(sql, args)
        }
        fn insert(&mut self, sql: &str, args: &[Val]) -> Result<i64, DbError> {
            self.0.insert(sql, args)
        }
        fn query(&mut self, sql: &str, args: &[Val]) -> Result<Vec<Vec<Val>>, DbError> {
            self.0.query(sql, args)
        }
        fn batch(&mut self, sql: &str) -> Result<(), DbError> {
            self.0.batch(sql)
        }
    }

    #[test]
    fn a_take_that_collided_is_asked_again_and_the_job_stays_this_workers() {
        let mut c = db();
        let id = job(&mut c, "a/job", 0);
        claim_job(&mut c, D, 5, "w-1").unwrap().unwrap();
        {
            // Stopped twice for colliding with another transaction: the job is still ours.
            let mut flaky = Colliding(&mut c, 2);
            let mut on = Claimed::new(&mut flaky, id, "w-1");
            on.begin(true).unwrap();
            assert!(!on.lost);
            finish(
                &mut Env { conn: &mut on, now_ms: 9, seed: 1, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
                &Effects::default(),
            )
            .unwrap();
        }
        assert_eq!(c.query("SELECT done_ms, claimed_by, attempts FROM kumi_jobs", &[]).unwrap(), vec![vec![Val::Int(9), Val::Null, Val::Int(0)]]);
        // And when the claim really is gone, the next try says so.
        let other = job(&mut c, "a/job", 0);
        claim_job(&mut c, D, 5, "w-1").unwrap().unwrap();
        c.exec("UPDATE kumi_jobs SET claimed_by = 'w-2' WHERE id = ?1", &[Val::Int(other)]).unwrap();
        let mut flaky = Colliding(&mut c, 1);
        let mut on = Claimed::new(&mut flaky, other, "w-1");
        let e = on.begin(true).unwrap_err();
        assert!(on.lost && e.0.starts_with(NOT_WAITING), "{e}");
    }

    #[test]
    fn a_claim_that_is_gone_starts_no_transaction() {
        let mut c = db();
        let id = job(&mut c, "a/job", 0);
        claim_job(&mut c, D, 5, "w-1").unwrap().unwrap();
        // The worker stalled; its claim was released as a dead one's and the job taken by another.
        assert_eq!(release_stale_jobs(&mut c, D, 5 + JOB_CLAIM_MS - 1).unwrap(), 0, "a claim stands for its full time");
        assert_eq!(release_stale_jobs(&mut c, D, 5 + JOB_CLAIM_MS).unwrap(), 1);
        assert_eq!(release_stale_jobs(&mut c, D, 5 + JOB_CLAIM_MS).unwrap(), 0, "released once");
        assert_eq!(int(&mut c, "SELECT attempts FROM kumi_jobs"), 1, "the run that never finished counts as an attempt");
        let other = claim_job(&mut c, D, 5 + JOB_CLAIM_MS, "w-2").unwrap().unwrap();
        assert_eq!((other.id, other.attempts), (id, 1));
        // The first worker wakes up and wants to run: it is told the job is not its own, the
        // body never runs, and the connection is left outside a transaction.
        let mut on = Claimed::new(&mut c, id, "w-1");
        let e = on.begin(true).unwrap_err();
        assert!(on.lost && e.0.starts_with(NOT_WAITING), "{e}");
        c.begin(true).unwrap();
        c.rollback().unwrap();
        assert_eq!(c.query("SELECT claimed_by, attempts FROM kumi_jobs", &[]).unwrap(), vec![vec![Val::Text("w-2".into()), Val::Int(1)]]);
    }

    #[test]
    fn a_run_that_was_given_up_on_reaches_the_database_no_more_and_never_commits() {
        let mut c = db();
        c.batch("CREATE TABLE work (id INTEGER PRIMARY KEY)").unwrap();
        let id = job(&mut c, "a/slow", 0);
        let claimed = claim_job(&mut c, D, 5, "w-1").unwrap().unwrap();
        {
            let mut on = Claimed::new(&mut c, id, "w-1");
            let watch = on.watch();
            on.begin(true).unwrap();
            on.exec("INSERT INTO work (id) VALUES (1)", &[]).unwrap();
            // The clock ran out while the script was busy.
            assert!(give_up(&watch));
            assert!(!give_up(&watch), "given up once");
            for refused in [on.exec("INSERT INTO work (id) VALUES (2)", &[]).map(|_| ()), on.query("SELECT 1", &[]).map(|_| ()), on.batch("SELECT 1")] {
                assert!(refused.unwrap_err().0.contains("KUMI_JOB_TIMEOUT"));
            }
            // The script finishes after all and wants to commit: refused, and not retryable.
            let e = finish(
                &mut Env { conn: &mut on, now_ms: 9, seed: 1, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
                &Effects::default(),
            )
            .unwrap_err();
            assert!(e.0.contains("was given up on") && !crate::postgres::rerun(&e), "{e}");
            // What the generated call does then: roll back. A new attempt does not begin either.
            on.rollback().unwrap();
            assert!(on.begin(true).unwrap_err().0.contains("KUMI_JOB_TIMEOUT"));
        }
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM work"), 0, "nothing of a run that was given up on is committed");
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE done_ms IS NULL"), 1);
        // It counts as a failed attempt of the job.
        assert!(fail_job(&mut c, D, &claimed, "w-1", "timeout: still running after 300 s", 10).unwrap());
        assert_eq!(c.query("SELECT attempts, claimed_by FROM kumi_jobs", &[]).unwrap(), vec![vec![Val::Int(1), Val::Null]]);
    }

    #[test]
    fn a_run_whose_commit_has_begun_is_not_given_up_on() {
        let mut c = db();
        c.batch("CREATE TABLE work (id INTEGER PRIMARY KEY)").unwrap();
        let id = job(&mut c, "a/job", 0);
        claim_job(&mut c, D, 5, "w-1").unwrap().unwrap();
        let mut on = Claimed::new(&mut c, id, "w-1");
        let watch = on.watch();
        on.begin(true).unwrap();
        on.exec("INSERT INTO work (id) VALUES (1)", &[]).unwrap();
        finish(
            &mut Env { conn: &mut on, now_ms: 9, seed: 1, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
            &Effects::default(),
        )
        .unwrap();
        // Too late to give it up: it is committed, and stays so.
        assert!(!give_up(&watch));
        assert!(on.query("SELECT 1", &[]).is_ok());
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM work"), 1);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE done_ms = 9"), 1);
        // An attempt whose commit failed and that starts over can be given up on again.
        let id = job(&mut c, "a/again", 0);
        claim_job(&mut c, D, 5, "w-2").unwrap().unwrap();
        let mut on = Claimed::new(&mut c, id, "w-2");
        let watch = on.watch();
        on.begin(true).unwrap();
        on.commit().unwrap();
        assert!(!give_up(&watch));
        on.begin(true).unwrap();
        assert!(give_up(&watch));
        assert!(on.commit().is_err());
        on.rollback().unwrap();
    }

    #[test]
    fn the_holder_of_the_files_lock_releases_what_a_dead_process_left_whatever_its_age() {
        let mut c = db();
        let (first, second, third) = (job(&mut c, "a/first", 10), job(&mut c, "a/second", 20), job(&mut c, "a/third", 30));
        for to in ["one@example.com", "two@example.com"] {
            c.exec("INSERT INTO kumi_outbox (to_addr, subject, body, created_ms) VALUES (?1, 's', 'b', 1)", &[to.into()]).unwrap();
        }
        c.exec(
            "INSERT INTO kumi_http (script, method, url, ctype, body, idem_key, created_ms) VALUES ('a/b', 'POST', 'https://example.com/', 'application/json', '{}', 'k', 1)",
            &[],
        )
        .unwrap();
        // A worker claims two jobs under one claim, a message and a stored request, and dies.
        let now = 1_000_000;
        assert_eq!(claim_jobs(&mut c, D, now, "dead-1", 2).unwrap().len(), 2);
        assert_eq!(claim_mails(&mut c, D, now, "dead-2", 1).unwrap().len(), 1);
        assert!(claim_http(&mut c, D, now, "dead-3").unwrap().is_some());
        // A millisecond later the age says nothing yet: nobody else may take any of it.
        assert_eq!(release_stale_jobs(&mut c, D, now + 1).unwrap(), 0);
        let third_job = claim_job(&mut c, D, now + 1, "w-1").unwrap().unwrap();
        assert_eq!(third_job.id, third);
        assert!(fail_job(&mut c, D, &third_job, "w-1", "x", now + 1).unwrap());
        assert_eq!(claim_mails(&mut c, D, now + 1, "w-2", 16).unwrap().len(), 1, "the message nobody had claimed");
        free_mails(&mut c, D, "w-2").unwrap();
        assert!(claim_http(&mut c, D, now + 1, "w-3").unwrap().is_none());
        // The worker that holds the file's lock knows the claims are a dead process's.
        assert_eq!(release_left_behind(&mut c, now + 1).unwrap(), (2, 1, 1));
        assert_eq!(
            c.query("SELECT id, attempts, claimed_by, run_at_ms FROM kumi_jobs WHERE id IN (?1, ?2) ORDER BY id", &[Val::Int(first), Val::Int(second)])
                .unwrap(),
            vec![vec![Val::Int(first), Val::Int(1), Val::Null, Val::Int(now + 1)], vec![Val::Int(second), Val::Int(0), Val::Null, Val::Int(now + 1)]],
            "the job that was running counts an attempt, the one behind it none; both are due now"
        );
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE claimed_by IS NOT NULL OR attempts > 0"), 0, "a released message counts nothing");
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_http WHERE claimed_by IS NOT NULL OR attempts > 0"), 0);
        // All of it can be claimed at once, and a second release finds nothing.
        assert_eq!(claim_jobs(&mut c, D, now + 1, "w-4", 8).unwrap().iter().map(|j| j.id).collect::<Vec<_>>(), vec![first, second]);
        assert_eq!(claim_mails(&mut c, D, now + 1, "w-5", 16).unwrap().len(), 2);
        assert!(claim_http(&mut c, D, now + 1, "w-6").unwrap().is_some());
        free_claim(&mut c, D, "w-4").unwrap();
        free_mails(&mut c, D, "w-5").unwrap();
        // (What this worker itself holds is not there yet when it releases: it does so before its first claim.)
    }

    #[test]
    fn a_database_that_is_no_file_has_no_lock_beside_it() {
        assert!(sole_worker(":memory:").is_none() && sole_worker("").is_none() && sole_worker("file:x?mode=memory").is_none());
        assert_eq!(lock_file("data/app.db"), "data/app.db-lock");
    }

    #[test]
    fn on_sqlite_no_claim_is_called_gone_by_its_name() {
        assert_eq!(or_gone(Dialect::Sqlite), "");
        let pg = or_gone(Dialect::Postgres);
        assert!(pg.contains("pg_locks") && pg.contains(&WORKER_LOCK.to_string()) && pg.contains("'^p[0-9]{1,9}-'"), "{pg}");
    }

    #[test]
    fn a_job_that_kills_its_worker_every_time_is_given_up_on() {
        let mut c = db();
        job(&mut c, "a/poison", 0);
        let mut now = 0;
        let mut runs = 0;
        while let Some(j) = claim_job(&mut c, D, now, &format!("w-{runs}")).unwrap() {
            // The worker dies here, every time. Another one finds the claim when it has gone stale.
            runs += 1;
            assert_eq!(j.attempts, runs - 1);
            now += JOB_CLAIM_MS;
            assert_eq!(release_stale_jobs(&mut c, D, now).unwrap(), 1);
            assert!(runs <= MAX_ATTEMPTS, "it is still being run");
        }
        assert_eq!(runs, MAX_ATTEMPTS);
        assert_eq!(int(&mut c, "SELECT attempts FROM kumi_jobs"), MAX_ATTEMPTS);
    }

    fn claim_mail(conn: &mut dyn Conn, dialect: Dialect, now: i64, claim: &str) -> Result<Option<ClaimedMail>, DbError> {
        Ok(claim_mails(conn, dialect, now, claim, 1)?.into_iter().next())
    }

    #[test]
    fn a_claim_takes_the_oldest_due_jobs_in_order_and_gives_back_what_was_not_run() {
        let mut c = db();
        // Queued out of order: what counts is when a job is due, then its id.
        let ids = [job(&mut c, "a", 300), job(&mut c, "b", 100), job(&mut c, "c", 100), job(&mut c, "later", 9000), job(&mut c, "d", 200)];
        let batch = claim_jobs(&mut c, D, 1000, "w-1", 3).unwrap();
        assert_eq!(batch.iter().map(|j| j.script.as_str()).collect::<Vec<_>>(), ["b", "c", "d"]);
        // All under the one claim; the fourth due job and the one not yet due are nobody's.
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE claimed_by = 'w-1' AND claimed_ms = 1000"), 3);
        assert_eq!(claim_jobs(&mut c, D, 1000, "w-2", 3).unwrap().iter().map(|j| j.id).collect::<Vec<_>>(), [ids[0]]);
        assert!(claim_jobs(&mut c, D, 1000, "w-3", 3).unwrap().is_empty());
        // The first of the batch runs and is done, in its own transaction, under the claim.
        {
            let mut on = Claimed::new(&mut c, batch[0].id, "w-1");
            on.begin(true).unwrap();
            let mut env =
                Env { conn: &mut on, now_ms: 1000, seed: 1, job: Some(batch[0].id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None };
            finish(&mut env, &Effects::default()).unwrap();
        }
        // The batch is cut short there: what it did not run is free again, with nothing
        // counted against it and nothing changed about when it is due.
        assert_eq!(free_claim(&mut c, D, "w-1").unwrap(), 2);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE claimed_ms IS NOT NULL AND claimed_by = 'w-1'"), 0);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE done_ms IS NOT NULL"), 1);
        assert_eq!(int(&mut c, "SELECT SUM(attempts) FROM kumi_jobs"), 0);
        // And is claimed again like any job that waits: the same two, oldest first.
        let again = claim_jobs(&mut c, D, 1001, "w-4", 8).unwrap();
        assert_eq!(again.iter().map(|j| (j.script.as_str(), j.attempts)).collect::<Vec<_>>(), [("c", 0), ("d", 0)]);
        // A job that was given back cannot be run under the claim that gave it back.
        let mut late = Claimed::new(&mut c, batch[1].id, "w-1");
        assert!(late.begin(true).is_err() && late.lost);
    }

    #[test]
    fn a_worker_that_dies_with_several_jobs_claimed_costs_only_the_one_it_was_running_an_attempt() {
        let mut c = db();
        for (script, run_at) in [("first", 100), ("second", 200), ("third", 300), ("alone", 400)] {
            job(&mut c, script, run_at);
        }
        let batch = claim_jobs(&mut c, D, 1000, "dead-1", 3).unwrap();
        assert_eq!(batch.len(), 3);
        // The first of them was done before the worker died in the second.
        c.exec("UPDATE kumi_jobs SET done_ms = 1001, claimed_ms = NULL, claimed_by = NULL WHERE id = ?1", &[Val::Int(batch[0].id)]).unwrap();
        // Another claim of one job, as old as that one: its job was the one running.
        assert_eq!(claim_jobs(&mut c, D, 1000, "dead-2", 1).unwrap().len(), 1);
        // While the claims stand, nothing is released, and no write is made to find that out.
        assert_eq!(release_stale_jobs(&mut c, D, 1000 + JOB_CLAIM_MS - 1).unwrap(), 0);
        assert_eq!(release_stale_jobs(&mut c, D, 1000 + JOB_CLAIM_MS).unwrap(), 3);
        let attempts = |c: &mut Sqlite, script: &str| int(c, &format!("SELECT attempts FROM kumi_jobs WHERE script = '{script}'"));
        // `second` was running: it counts. `third` had not begun: it does not. `alone` was running: it counts.
        assert_eq!([attempts(&mut c, "first"), attempts(&mut c, "second"), attempts(&mut c, "third"), attempts(&mut c, "alone")], [0, 1, 0, 1]);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE done_ms IS NULL AND claimed_ms IS NULL AND claimed_by IS NULL"), 3);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE error LIKE 'the worker that had taken this job stopped%'"), 2);
        // All three are due now and run in order again; a job that kills its worker every
        // time is so given up on by itself, without taking the jobs behind it along.
        let again = claim_jobs(&mut c, D, 1000 + JOB_CLAIM_MS, "w-9", 8).unwrap();
        assert_eq!(again.iter().map(|j| (j.script.as_str(), j.attempts)).collect::<Vec<_>>(), [("second", 1), ("third", 0), ("alone", 1)]);
    }

    /// The outbox as a pass leaves it: (recipient, sent, attempts, claimed) in order.
    fn outbox(c: &mut Sqlite) -> Vec<(String, bool, i64, bool)> {
        c.query("SELECT to_addr, sent_ms IS NOT NULL, attempts, claimed_ms IS NOT NULL FROM kumi_outbox ORDER BY id", &[])
            .unwrap()
            .into_iter()
            .map(|r| match r.as_slice() {
                [Val::Text(to), Val::Int(sent), Val::Int(attempts), Val::Int(claimed)] => (to.clone(), *sent != 0, *attempts, *claimed != 0),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_mail_pass_that_fails_in_the_middle_sends_nothing_twice_and_loses_nothing() {
        let mut c = db();
        for n in 1..=5 {
            c.exec("INSERT INTO kumi_outbox (to_addr, subject, body, created_ms) VALUES (?1, 's', 'b', 0)", &[format!("m{n}@example.com").into()]).unwrap();
        }
        let mut state = State::new("d00000000".to_string());
        let mut went: Vec<String> = Vec::new();
        // The connection is lost at the third message: the first two are the server's.
        let sent = deliver_mail(&mut c, D, &mut state, &mut |m| {
            if m.to == "m3@example.com" {
                return Err("smtp: the server closed the connection".to_string());
            }
            went.push(m.to.clone());
            Ok(Some(format!("re_{}", m.id)))
        })
        .unwrap();
        assert_eq!(c.query("SELECT provider_id FROM kumi_outbox WHERE to_addr = 'm1@example.com'", &[]).unwrap(), vec![vec![Val::Text("re_1".into())]]);
        assert_eq!((sent, went.as_slice()), (2, &["m1@example.com".to_string(), "m2@example.com".to_string()][..]));
        let row = |to: &str, sent: bool, attempts: i64| (to.to_string(), sent, attempts, false);
        // Two sent, the third counted and kept with its reason, the last two untouched; no claim is left.
        assert_eq!(
            outbox(&mut c),
            [
                row("m1@example.com", true, 0),
                row("m2@example.com", true, 0),
                row("m3@example.com", false, 1),
                row("m4@example.com", false, 0),
                row("m5@example.com", false, 0)
            ]
        );
        assert_eq!(
            c.query("SELECT error FROM kumi_outbox WHERE to_addr = 'm3@example.com'", &[]).unwrap(),
            vec![vec![Val::Text("smtp: the server closed the connection".into())]]
        );
        // No message is tried while the pause after a failure lasts.
        assert!(state.mail_after > now_ms());
        assert_eq!(deliver_mail(&mut c, D, &mut state, &mut |_| panic!("nothing is delivered during the pause")).unwrap(), 0);
        // After it the two that were not come to go out, once each; the failed one waits for its own time.
        state.mail_after = 0;
        let sent = deliver_mail(&mut c, D, &mut state, &mut |m| {
            went.push(m.to.clone());
            Ok(None)
        })
        .unwrap();
        assert_eq!(sent, 2);
        assert_eq!(went, ["m1@example.com", "m2@example.com", "m4@example.com", "m5@example.com"]);
        // And then that one too, when it is due, exactly once.
        c.exec("UPDATE kumi_outbox SET retry_ms = 0 WHERE to_addr = 'm3@example.com'", &[]).unwrap();
        deliver_mail(&mut c, D, &mut state, &mut |m| {
            went.push(m.to.clone());
            Ok(None)
        })
        .unwrap();
        assert_eq!(went.len(), 5);
        assert_eq!(went.iter().collect::<std::collections::BTreeSet<_>>().len(), 5, "{went:?}");
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE sent_ms IS NULL OR claimed_ms IS NOT NULL"), 0);
    }

    #[test]
    fn a_mail_pass_takes_the_messages_a_batch_at_a_time_until_none_is_due() {
        let mut c = db();
        let total = MAIL_BATCH * 2 + 3;
        for n in 0..total {
            c.exec("INSERT INTO kumi_outbox (to_addr, subject, body, created_ms) VALUES (?1, 's', 'b', 0)", &[format!("m{n}@example.com").into()]).unwrap();
        }
        let mut state = State::new("d00000000".to_string());
        let mut went = Vec::new();
        let sent = deliver_mail(&mut c, D, &mut state, &mut |m| {
            went.push(m.to.clone());
            Ok(None)
        })
        .unwrap();
        assert_eq!(sent, total);
        // In the order they were stored, each once.
        assert_eq!(went, (0..total).map(|n| format!("m{n}@example.com")).collect::<Vec<_>>());
        // Three claims for 35 messages (16, 16, 3), and a fourth look that found nothing.
        assert_eq!(state.claims, 4);
    }

    #[test]
    fn mail_is_claimed_once_and_tried_again_later_each_time() {
        let mut c = db();
        c.batch("INSERT INTO kumi_outbox (to_addr, subject, body, created_ms) VALUES ('a@example.com', 's', 'b', 0), ('b@example.com', 's', 'b', 0)").unwrap();
        let a = claim_mail(&mut c, D, 1000, "w-1").unwrap().unwrap();
        let b = claim_mail(&mut c, D, 1000, "w-2").unwrap().unwrap();
        assert_eq!((a.to.as_str(), b.to.as_str()), ("a@example.com", "b@example.com"));
        // Both are held: nobody else gets them while the claims stand.
        assert!(claim_mail(&mut c, D, 1000 + MAIL_CLAIM_MS - 1, "w-3").unwrap().is_none());
        // A claim whose worker died before recording the outcome runs out, and the message is sent again.
        assert_eq!(claim_mail(&mut c, D, 1000 + MAIL_CLAIM_MS, "w-3").unwrap().map(|m| m.id), Some(a.id));
        // A failed delivery is tried again after a minute, then after four, sixteen, sixty-four.
        assert_eq!([0, 1, 2, 3].map(mail_backoff_ms), [60_000, 240_000, 960_000, 3_840_000]);
        assert_eq!([0, 1, 2, 3].map(job_backoff_ms), [1000, 2000, 4000, 8000]);
        c.exec("UPDATE kumi_outbox SET attempts = 1, retry_ms = 500000, claimed_ms = NULL, claimed_by = NULL WHERE id = ?1", &[Val::Int(b.id)]).unwrap();
        c.exec("UPDATE kumi_outbox SET sent_ms = 1 WHERE id = ?1", &[Val::Int(a.id)]).unwrap();
        assert!(claim_mail(&mut c, D, 499_999, "w-4").unwrap().is_none());
        assert_eq!(claim_mail(&mut c, D, 500_000, "w-4").unwrap().map(|m| (m.id, m.attempts)), Some((b.id, 1)));
        // "Send again" in the dashboard puts the attempts back to 0: due at once, whatever was planned.
        c.exec("UPDATE kumi_outbox SET attempts = 0, retry_ms = 900000, claimed_ms = NULL, claimed_by = NULL WHERE id = ?1", &[Val::Int(b.id)]).unwrap();
        assert!(claim_mail(&mut c, D, 600_000, "w-5").unwrap().is_some());
    }

    #[test]
    fn a_mail_setting_that_cannot_deliver_is_refused_at_start() {
        // Read from the environment at start; here only the cases that need none set.
        if std::env::var_os("KUMI_MAIL").is_none() {
            assert_eq!(mail_config(), Ok(()));
        }
    }

    #[test]
    fn finished_jobs_mail_and_http_older_than_the_cutoff_are_swept_while_pending_and_recent_rows_stay() {
        let mut c = db();
        let day = 86_400_000i64;
        // Jobs: one old done, one recent done, one pending, one failed (done_ms IS NULL)
        c.batch(&format!(
            "INSERT INTO kumi_jobs (script, payload, run_at_ms, done_ms) VALUES \
             ('a', '{{}}', 0, {d1}), ('a', '{{}}', 0, {d25}), ('a', '{{}}', 0, NULL); \
             INSERT INTO kumi_jobs (script, payload, run_at_ms, attempts, error) VALUES \
             ('a', '{{}}', 0, 5, 'boom'); \
             INSERT INTO kumi_outbox (to_addr, subject, body, created_ms, sent_ms) VALUES \
             ('old@x', 's', 'b', 0, {d1}), ('new@x', 's', 'b', 0, {d25}), ('wait@x', 's', 'b', 0, NULL); \
             INSERT INTO kumi_http (script, method, url, ctype, body, idem_key, created_ms, sent_ms) VALUES \
             ('a', 'POST', 'https://x', 'application/json', '{{}}', 'k1', 0, {d1}), \
             ('a', 'POST', 'https://x', 'application/json', '{{}}', 'k2', 0, {d25}), \
             ('a', 'POST', 'https://x', 'application/json', '{{}}', 'k3', 0, NULL);",
            d1 = day,
            d25 = 25 * day,
        ))
        .unwrap();
        // Cutoff at day 10 removes only the three day-1 finished rows.
        assert_eq!(sweep_finished(&mut c, D, 10 * day), Ok(3));
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs"), 3);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_outbox"), 2);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_http"), 2);
        // Second sweep at the same cutoff is a read-only no-op.
        assert_eq!(sweep_finished(&mut c, D, 10 * day), Ok(0));
        // Cutoff at day 30 removes the three day-25 finished rows, leaving pending/failed rows untouched.
        assert_eq!(sweep_finished(&mut c, D, 30 * day), Ok(3));
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE done_ms IS NULL"), 2);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE sent_ms IS NULL"), 1);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_http WHERE sent_ms IS NULL"), 1);
    }

    #[test]
    fn custom_retry_backoff_and_max_attempts_are_honored() {
        let mut c = db();
        // Job with custom max_attempts = 2 (instead of default 5).
        let id = c.insert("INSERT INTO kumi_jobs (script, payload, run_at_ms, max_attempts) VALUES ('a/fast', '{}', 0, 2) RETURNING id", &[]).unwrap();
        let j1 = claim_job(&mut c, D, 1_000, "w-1").unwrap().unwrap();
        assert_eq!(j1.id, id);
        assert_eq!(j1.max_attempts, Some(2));
        // Attempt 1 fails -> still retryable (1 < 2).
        assert!(fail_job(&mut c, D, &j1, "w-1", "transient", 1_000).unwrap());
        let j2 = claim_job(&mut c, D, 100_000, "w-1").unwrap().unwrap();
        assert_eq!(j2.attempts, 1);
        // Attempt 2 fails -> row is updated and exhausted (2 >= 2), so no longer claimable.
        assert!(fail_job(&mut c, D, &j2, "w-1", "permanent", 100_000).unwrap());
        assert!(claim_job(&mut c, D, 999_999, "w-1").unwrap().is_none());
        // Verify custom backoff exponential clamping (0-based failure index).
        assert_eq!(backoff_for(0, 2_000, 10_000), 2_000);
        assert_eq!(backoff_for(1, 2_000, 10_000), 4_000);
        assert_eq!(backoff_for(2, 2_000, 10_000), 8_000);
        assert_eq!(backoff_for(3, 2_000, 10_000), 10_000);
        assert_eq!(backoff_for(20, 2_000, 10_000), 10_000);
    }

    #[test]
    fn an_unlimited_job_does_not_bypass_the_next_jobs_limit() {
        let mut c = db();
        let first = job(&mut c, "reports/build", 0);
        let limited = job(&mut c, "sync/team", 0);
        job(&mut c, "sync/team", 0);
        c.exec("UPDATE kumi_jobs SET conc_key = 'one', conc_limit = 1 WHERE script = 'sync/team'", &[]).unwrap();
        let batch = claim_jobs(&mut c, D, 1, "w-1", JOB_BATCH).unwrap();
        assert_eq!(batch.iter().map(|j| j.id).collect::<Vec<_>>(), [first]);
        let batch = claim_jobs(&mut c, D, 1, "w-2", JOB_BATCH).unwrap();
        assert_eq!(batch.iter().map(|j| j.id).collect::<Vec<_>>(), [limited]);
        assert!(claim_jobs(&mut c, D, 1, "w-3", JOB_BATCH).unwrap().is_empty());
    }

    #[test]
    fn per_key_concurrency_limit_holds_back_same_key_while_allowing_other_keys() {
        let mut c = db();
        let a1 = c
            .insert(
                "INSERT INTO kumi_jobs (script, payload, run_at_ms, conc_key, conc_limit) VALUES ('sync/team', '{\"team_id\":1}', 0, '1', 1) RETURNING id",
                &[],
            )
            .unwrap();
        let a2 = c
            .insert(
                "INSERT INTO kumi_jobs (script, payload, run_at_ms, conc_key, conc_limit) VALUES ('sync/team', '{\"team_id\":1}', 0, '1', 1) RETURNING id",
                &[],
            )
            .unwrap();
        let b1 = c
            .insert(
                "INSERT INTO kumi_jobs (script, payload, run_at_ms, conc_key, conc_limit) VALUES ('sync/team', '{\"team_id\":2}', 0, '2', 1) RETURNING id",
                &[],
            )
            .unwrap();
        // Batch claim drops to 1 when a concurrency-limited job is at head, claiming a1 first.
        let batch1 = claim_jobs(&mut c, D, 1_000, "w-1", 16).unwrap();
        assert_eq!(batch1.iter().map(|j| j.id).collect::<Vec<_>>(), vec![a1]);
        // Second claim skips a2 (team 1 already at limit 1) and claims b1 (team 2).
        let batch2 = claim_jobs(&mut c, D, 1_000, "w-2", 16).unwrap();
        assert_eq!(batch2.iter().map(|j| j.id).collect::<Vec<_>>(), vec![b1]);
        // Third claim finds nothing while a1 is still in-flight.
        assert!(claim_jobs(&mut c, D, 1_000, "w-3", 16).unwrap().is_empty());
        // Finishing a1 immediately unblocks a2.
        c.exec("UPDATE kumi_jobs SET done_ms = 2000 WHERE id = ?1", &[Val::Int(a1)]).unwrap();
        let batch3 = claim_jobs(&mut c, D, 2_000, "w-3", 16).unwrap();
        assert_eq!(batch3.iter().map(|j| j.id).collect::<Vec<_>>(), vec![a2]);
    }

    #[test]
    fn multistep_continuation_job_preserves_policy_and_scopes_dedupe_key() {
        let mut c = db();
        let steps = &["fetch", "enrich", "finalize"];
        let active = crate::run::ActiveJob {
            script: "pipe/run",
            payload: r#"{"id":42}"#.to_string(),
            dedupe_key: Some("orig:42".to_string()),
            attempt: 2,
            step: Some("fetch".to_string()),
            max_attempts: Some(7),
            conc_key: Some("42".to_string()),
            conc_limit: Some(1),
            started: Some(Instant::now()),
        };
        let _guard = crate::run::enter_active_job(active);
        let ji = crate::run::JobInfo::for_call(MAX_ATTEMPTS);
        assert_eq!((ji.attempt(), ji.max_attempts(), ji.is_last_attempt()), (2, 7, false));
        assert!(ji.elapsed_ms() >= 0);
        let mut js = crate::run::JobSteps::for_call(steps);
        assert_eq!(js.current(), "fetch");
        assert!(js.advance(250));
        let (next, delay) = js.next.unwrap();
        assert_eq!(next, "enrich");
        assert_eq!(delay, 250);
        let cont = crate::run::continuation_job("pipe/run", &next, delay).unwrap();
        assert_eq!(cont.script, "pipe/run");
        assert_eq!(cont.payload, r#"{"id":42}"#);
        assert_eq!(cont.delay_ms, 250);
        assert_eq!(cont.key.as_deref(), Some("orig:42#step:enrich"));
        assert_eq!(cont.max_attempts, Some(7));
        assert_eq!(cont.conc_key.as_deref(), Some("42"));
        assert_eq!(cont.conc_limit, Some(1));
        assert_eq!(cont.step.as_deref(), Some("enrich"));
        // Flush into kumi_jobs and verify stored columns.
        let fx = crate::run::Effects { jobs: vec![cont], ..Default::default() };
        crate::run::flush(&mut c, 5_000, &fx).unwrap();
        let row = c.query("SELECT script, payload, run_at_ms, dedupe_key, max_attempts, conc_key, conc_limit, step FROM kumi_jobs", &[]).unwrap();
        assert_eq!(
            row,
            vec![vec![
                Val::Text("pipe/run".into()),
                Val::Text(r#"{"id":42}"#.into()),
                Val::Int(5_250),
                Val::Text("orig:42#step:enrich".into()),
                Val::Int(7),
                Val::Text("42".into()),
                Val::Int(1),
                Val::Text("enrich".into()),
            ]]
        );
    }

    #[test]
    fn mail_from_tags_and_idempotency_key_roundtrip_and_same_domain_guard() {
        assert_eq!(effective_from("noreply@example.com", None).unwrap(), "noreply@example.com");
        assert_eq!(effective_from("noreply@example.com", Some("alerts@example.com")).unwrap(), "alerts@example.com");
        assert_eq!(effective_from("App <noreply@example.com>", Some("Alerts <alerts@EXAMPLE.COM>")).unwrap(), "Alerts <alerts@EXAMPLE.COM>");
        let spoof = effective_from("noreply@example.com", Some("boss@evil.org")).unwrap_err();
        assert!(spoof.contains("does not match KUMI_MAIL_FROM domain"), "{spoof}");
        assert!(effective_from("noreply@example.com", Some("alerts@example.com\r\nBcc: x@y.z")).is_err());

        let mut c = db();
        let mail = crate::run::Mail::new("ada@example.com", "Digest", "hello")
            .html("<p>hello</p>")
            .from("Alerts <alerts@example.com>")
            .tag("category", "digest")
            .tag("run", "42")
            .idempotency_key("digest-42-ada");
        let fx = Effects { mails: vec![mail], ..Default::default() };
        crate::run::flush(&mut c, 100, &fx).unwrap();
        let claimed = claim_mail(&mut c, D, 200, "w-1").unwrap().unwrap();
        assert_eq!(claimed.from_addr.as_deref(), Some("Alerts <alerts@example.com>"));
        assert_eq!(claimed.tags.as_deref(), Some(r#"[{"name":"category","value":"digest"},{"name":"run","value":"42"}]"#));
        assert_eq!(claimed.idem_key.as_deref(), Some("digest-42-ada"));
    }

    #[test]
    fn job_output_persists_on_finish_and_truncates_over_64kb() {
        let mut c = db();
        let id1 = job(&mut c, "a/small", 0);
        c.begin(true).unwrap();
        let mut env =
            crate::run::Env { conn: &mut c, now_ms: 1_000, seed: 1, job: Some(id1), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None };
        finish(&mut env, &Effects { job_output: Some(r#"{"processed":42}"#.into()), ..Default::default() }).unwrap();
        assert_eq!(c.query("SELECT output FROM kumi_jobs WHERE id = ?1", &[Val::Int(id1)]).unwrap(), vec![vec![Val::Text(r#"{"processed":42}"#.into())]]);

        let id2 = job(&mut c, "a/huge", 0);
        let big = format!("{{\"blob\":\"{}\"}}", "x".repeat(70_000));
        c.begin(true).unwrap();
        let mut env =
            crate::run::Env { conn: &mut c, now_ms: 2_000, seed: 1, job: Some(id2), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None };
        finish(&mut env, &Effects { job_output: Some(big.clone()), ..Default::default() }).unwrap();
        assert_eq!(
            c.query("SELECT output FROM kumi_jobs WHERE id = ?1", &[Val::Int(id2)]).unwrap(),
            vec![vec![Val::Text(format!("{{\"_truncated\":true,\"bytes\":{}}}", big.len()))]]
        );
    }

    #[test]
    fn mail_webhook_url_validation_requires_https_or_loopback() {
        assert!(validate_mail_webhook_url("https://mail.example.com/v1/send").is_ok());
        assert!(validate_mail_webhook_url("http://127.0.0.1:8080/send").is_ok());
        assert!(validate_mail_webhook_url("http://localhost:3000/mail").is_ok());
        assert!(validate_mail_webhook_url("http://[::1]:8080/mail").is_ok());
        assert!(validate_mail_webhook_url("http://mail.example.com/send").is_err());
        assert!(validate_mail_webhook_url("http://localhost.evil.com/send").is_err());
        assert!(validate_mail_webhook_url("http://127.0.0.1.evil.com/send").is_err());
        assert!(validate_mail_webhook_url("https://").is_err());
        assert!(validate_mail_webhook_url("https://mail.example.com/send\r\nX-Inject: 1").is_err());
    }

    #[test]
    fn mail_webhook_delivers_json_with_bearer_and_idempotency_key_and_records_provider_id() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = r#"{"id":"msg_wh_42"}"#;
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            sock.write_all(resp.as_bytes()).unwrap();
            req
        });

        let payload = r#"{"to":"ada@example.com","subject":"Welcome","text":"Hi Ada","from":"noreply@example.com"}"#;
        let url = format!("http://{addr}/v1/mail");
        let id = deliver_http_json(&url, "mail-webhook", payload, Some("tok_secret_123"), Some("welcome-1")).unwrap();
        let req = srv.join().unwrap();
        assert_eq!(id.as_deref(), Some("msg_wh_42"));
        let lower = req.to_ascii_lowercase();
        assert!(req.starts_with("POST /v1/mail HTTP/1.1"), "{req}");
        assert!(lower.contains("authorization: bearer tok_secret_123"), "{req}");
        assert!(lower.contains("idempotency-key: welcome-1"), "{req}");
        assert!(req.contains("\"to\":\"ada@example.com\"") && req.contains("\"from\":\"noreply@example.com\""), "{req}");
    }
}
