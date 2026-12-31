//! Two pools over one SQLite file: one for everything that reads and for the job queue's
//! own bookkeeping, and a pool of one connection for the app's writes. SQLite allows a
//! single writer at a time, so a pool of one queues the app's writes in the application
//! instead of letting connections collide on the file lock.
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteOperation, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Sqlite, SqlitePool, Transaction};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The table apalis-sqlite keeps its jobs in.
const JOBS_TABLE: &str = "Jobs";

#[derive(Clone)]
pub struct Db {
    pub pool: SqlitePool,
    writer: SqlitePool,
    listeners: Arc<Mutex<Vec<UnboundedSender<()>>>>,
}

impl Db {
    /// WAL, `synchronous=NORMAL`, foreign keys on and a busy timeout of 5 s on every connection.
    ///
    /// The writing connection also tells the workers when a job is inserted, through SQLite's
    /// update hook. That is what `SqliteStorage::connect_with_callback` sets up; it takes only
    /// a URL, which cannot carry these settings, so the hook is set here in the same way.
    pub async fn open(path: &str) -> Result<Db, sqlx::Error> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));
        let listeners: Arc<Mutex<Vec<UnboundedSender<()>>>> = Arc::default();
        let hooked = listeners.clone();
        let writer = SqlitePoolOptions::new()
            .max_connections(1)
            .after_connect(move |conn, _| {
                let hooked = hooked.clone();
                Box::pin(async move {
                    conn.lock_handle().await?.set_update_hook(move |event| {
                        if event.operation == SqliteOperation::Insert && event.table == JOBS_TABLE {
                            hooked.lock().unwrap().retain(|listener| listener.unbounded_send(()).is_ok());
                        }
                    });
                    Ok(())
                })
            })
            .connect_with(options.clone())
            .await?;
        Ok(Db { pool: SqlitePoolOptions::new().connect_with(options).await?, writer, listeners })
    }

    /// A transaction on the writing connection. It takes SQLite's write lock at once, so it
    /// cannot find the database changed under it by the queue's own writes.
    pub async fn write(&self) -> Result<Transaction<'static, Sqlite>, sqlx::Error> {
        self.writer.begin_with("BEGIN IMMEDIATE").await
    }

    /// A stream that yields whenever a job is inserted through the writing connection.
    pub fn job_inserts(&self) -> UnboundedReceiver<()> {
        let (tx, rx) = unbounded();
        self.listeners.lock().unwrap().push(tx);
        rx
    }
}

/// The server's clock in Unix milliseconds.
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
