//! The background work: the welcome mail, the report and the sweep, as apalis workers on
//! apalis-sqlite, whose `Jobs` and `Workers` tables live in the app's database.
use crate::db::{Db, now_ms};
use apalis::prelude::*;
use apalis_cron::{CronScheduler, Tick};
use apalis_sqlite::Config;
use apalis_sqlite::{SqliteConnection, SqliteStorage};
use cron::Schedule;
use futures::StreamExt;
use lettre::message::header::{HeaderName, HeaderValue};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use std::time::Duration;

/// 30 days before T0 of the seed.
const CUTOFF_MS: i64 = 1_787_408_000_000;

/// How often a worker looks at its queue when nothing woke it: the interval of the
/// event-driven example in apalis-sqlite's README.
const POLL: Duration = Duration::from_millis(500);

/// When a worker looks at its queue: as soon as a job is inserted (SQLite's update hook on
/// the connection the requests write on), and every `POLL` for what that misses, such as a
/// failed job that is due again. This is the "Event-Driven Worker" of apalis-sqlite's README.
/// A worker with no strategy sleeps until its next heartbeat, 30 s later.
fn wake(db: &Db, batch_size: usize) -> Strategy {
    Strategy::new().stream(db.job_inserts().ready_chunks(batch_size)).interval(POLL)
}

pub type Smtp = AsyncSmtpTransport<Tokio1Executor>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WelcomeJob {
    pub account_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportJob {
    pub report_id: i64,
}

/// Create or update the queue's tables. apalis-sqlite's own `setup` would also switch
/// `synchronous` off on the connection it runs on; the migrations alone leave the
/// connections as `db.rs` opens them.
pub async fn migrate(db: &Db) -> Result<(), sqlx::migrate::MigrateError> {
    SqliteStorage::<()>::migrations().run(&db.pool).await
}

/// Queue a job on the connection of the caller's transaction: the job is committed with the
/// rows of that transaction, or not at all.
pub async fn enqueue<T: Serialize>(conn: &mut SqliteConnection, job: &T) -> Result<(), crate::error::AppError> {
    let task = TaskBuilder::new(serde_json::to_vec(job)?).build();
    apalis_sqlite::queries::push_tasks(conn, std::any::type_name::<T>(), &[task]).await?;
    Ok(())
}

/// The SMTP server mail goes to: no TLS and no sign-in.
pub fn smtp(host: &str, port: u16) -> Smtp {
    Smtp::builder_dangerous(host).port(port).build()
}

pub fn welcome_message(id: i64, email: &str, name: &str) -> Result<Message, BoxDynError> {
    Ok(Message::builder()
        .from("welcome@example.com".parse()?)
        .to(email.parse()?)
        .subject(format!("Welcome, {name}"))
        .raw_header(HeaderValue::new(HeaderName::new_from_ascii_str("X-Account"), id.to_string()))
        .body(format!("Hello {name}, your account {id} is ready."))?)
}

/// Send the welcome mail of an account, then note that it was sent.
pub async fn send_welcome<M>(db: &Db, mailer: &M, account_id: i64) -> Result<(), BoxDynError>
where
    M: AsyncTransport + Sync,
    M::Error: std::error::Error + Send + Sync + 'static,
{
    let account: Option<(String, String)> = sqlx::query_as("SELECT email, name FROM accounts WHERE id = ?").bind(account_id).fetch_optional(&db.pool).await?;
    let Some((email, name)) = account else { return Ok(()) };
    mailer.send(welcome_message(account_id, &email, &name)?).await?;
    let mut tx = db.write().await?;
    sqlx::query("UPDATE accounts SET welcomed = 1 WHERE id = ?").bind(account_id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

/// Compute a report in one transaction: its account, the count and sum of the account's orders, the update.
pub async fn compute_report(db: &Db, report_id: i64) -> Result<(), BoxDynError> {
    let mut tx = db.write().await?;
    let account: Option<i64> = sqlx::query_scalar("SELECT account_id FROM reports WHERE id = ?").bind(report_id).fetch_optional(&mut *tx).await?;
    let Some(account_id) = account else { return Ok(()) };
    let (orders, total): (i64, i64) =
        sqlx::query_as("SELECT COUNT(*), COALESCE(SUM(amount), 0) FROM orders WHERE account_id = ?").bind(account_id).fetch_one(&mut *tx).await?;
    sqlx::query("UPDATE reports SET orders = ?, total = ?, status = 'done', done_ms = ?, runs = runs + 1 WHERE id = ?")
        .bind(orders)
        .bind(total)
        .bind(now_ms())
        .bind(report_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Mark the accounts last seen before the cut-off as dormant and record the run.
pub async fn sweep(db: &Db) -> Result<u64, BoxDynError> {
    let mut tx = db.write().await?;
    let marked = sqlx::query("UPDATE accounts SET dormant = 1 WHERE dormant = 0 AND last_seen_ms < ?").bind(CUTOFF_MS).execute(&mut *tx).await?.rows_affected();
    sqlx::query("INSERT INTO sweeps (ran_ms, marked) VALUES (?, ?)").bind(now_ms()).bind(marked as i64).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(marked)
}

async fn welcome_task(job: WelcomeJob, db: Data<Db>, mailer: Data<Smtp>) -> Result<(), BoxDynError> {
    send_welcome(&db, &*mailer, job.account_id).await
}

async fn report_task(job: ReportJob, db: Data<Db>) -> Result<(), BoxDynError> {
    compute_report(&db, job.report_id).await
}

async fn sweep_task(_: Tick, db: Data<Db>) -> Result<(), BoxDynError> {
    sweep(&db).await.map(|_| ())
}

/// The three workers under one monitor: one per queue, and one on a schedule of every 5 seconds.
///
/// A worker's name carries the number of its restart, as in the monitor's documentation.
/// apalis-sqlite does not let a worker register under a name that was seen in the last 30 s, which
/// is what a process finds when it is started again right after it was killed: the worker then
/// fails, the monitor starts it again, and it registers under its next name.
pub fn monitor(db: Db, mailer: Smtp) -> Monitor {
    let (welcome_db, report_db, sweep_db) = (db.clone(), db.clone(), db);
    Monitor::new()
        .should_restart(|worker, _| worker.restarts() < 5)
        .register(move |restarts| {
            let queue = SqliteStorage::<WelcomeJob>::new(&welcome_db.pool).poll_with_strategy(wake(&welcome_db, Config::default().batch_size));
            WorkerBuilder::new(format!("welcome-worker-run-{restarts}")).backend(queue).data(welcome_db.clone()).data(mailer.clone()).build(welcome_task)
        })
        .register(move |restarts| {
            let queue = SqliteStorage::<ReportJob>::new(&report_db.pool).poll_with_strategy(wake(&report_db, Config::default().batch_size));
            WorkerBuilder::new(format!("report-worker-run-{restarts}")).backend(queue).data(report_db.clone()).build(report_task)
        })
        .register(move |_| {
            let every_5_seconds = Schedule::from_str("*/5 * * * * *").expect("a valid schedule");
            WorkerBuilder::new("sweep-worker").backend(CronScheduler::new(every_5_seconds)).data(sweep_db.clone()).build(sweep_task)
        })
}
