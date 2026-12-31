//! Two pools over one SQLite file: many readers, one writer. SQLite allows a single writer
//! at a time, so a pool of one queues writes in the application instead of letting
//! connections collide and retry on the file lock.
use crate::error::AppError;
use deadpool_sqlite::{Config, Hook, HookError, Pool, PoolConfig, Runtime};
use rusqlite::Connection;

const PRAGMAS: &str = "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;";

#[derive(Clone)]
pub struct Db {
    read: Pool,
    write: Pool,
}

fn pool(path: &str, size: Option<usize>) -> Result<Pool, Box<dyn std::error::Error>> {
    let mut cfg = Config::new(path);
    cfg.pool = size.map(PoolConfig::new);
    let pool = cfg
        .builder(Runtime::Tokio1)?
        .post_create(Hook::async_fn(|conn, _| {
            Box::pin(async move {
                conn.interact(|c| c.execute_batch(PRAGMAS))
                    .await
                    .map_err(|e| HookError::message(e.to_string()))?
                    .map_err(|e| HookError::message(e.to_string()))
            })
        }))
        .build()?;
    Ok(pool)
}

impl Db {
    pub fn open(path: &str) -> Result<Db, Box<dyn std::error::Error>> {
        Ok(Db { read: pool(path, std::env::var("READERS").ok().and_then(|v| v.parse().ok()))?, write: pool(path, Some(1))? })
    }

    /// Run `f` on a reading connection, off the async threads.
    pub async fn read<T, F>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        Ok(self.read.get().await?.interact(f).await??)
    }

    /// Run `f` on the writing connection, off the async threads.
    pub async fn write<T, F>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        Ok(self.write.get().await?.interact(f).await??)
    }
}
