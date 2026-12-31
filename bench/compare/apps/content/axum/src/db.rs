//! A pool of connections to one SQLite file. The site only reads, so there is no writer.
use crate::error::AppError;
use deadpool_sqlite::{Config, Hook, HookError, Pool, PoolConfig, Runtime};
use rusqlite::Connection;

const PRAGMAS: &str = "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;";

#[derive(Clone)]
pub struct Db {
    read: Pool,
}

impl Db {
    pub fn open(path: &str) -> Result<Db, Box<dyn std::error::Error>> {
        let mut cfg = Config::new(path);
        cfg.pool = std::env::var("READERS").ok().and_then(|v| v.parse().ok()).map(PoolConfig::new);
        let read = cfg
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
        Ok(Db { read })
    }

    /// Run `f` on a connection, off the async threads.
    pub async fn read<T, F>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        Ok(self.read.get().await?.interact(f).await??)
    }
}
