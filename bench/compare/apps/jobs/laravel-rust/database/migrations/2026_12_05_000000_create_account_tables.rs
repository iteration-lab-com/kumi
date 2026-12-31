use laravel::db::{self, AnyTransaction};

/// The tables of ../../schema.sql, statement for statement. `IF NOT EXISTS`, because a deployed
/// database is made from that file before `migrate` adds the queue's tables to it (seed.sh); the
/// tests build theirs from this migration.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    db::query!(
        tx,
        "CREATE TABLE IF NOT EXISTS accounts (
           id INTEGER PRIMARY KEY,
           email TEXT NOT NULL UNIQUE,
           name TEXT NOT NULL,
           created_ms INTEGER NOT NULL,
           last_seen_ms INTEGER NOT NULL,
           welcomed INTEGER NOT NULL,
           dormant INTEGER NOT NULL
         )"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX IF NOT EXISTS accounts_seen ON accounts (dormant, last_seen_ms)").statement().await?;

    db::query!(
        tx,
        "CREATE TABLE IF NOT EXISTS orders (
           id INTEGER PRIMARY KEY,
           account_id INTEGER NOT NULL REFERENCES accounts (id),
           amount INTEGER NOT NULL
         )"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX IF NOT EXISTS orders_account ON orders (account_id, id)").statement().await?;

    db::query!(
        tx,
        "CREATE TABLE IF NOT EXISTS reports (
           id INTEGER PRIMARY KEY,
           account_id INTEGER NOT NULL REFERENCES accounts (id),
           status TEXT NOT NULL,
           queued_ms INTEGER NOT NULL,
           done_ms INTEGER,
           orders INTEGER,
           total INTEGER,
           runs INTEGER NOT NULL
         )"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX IF NOT EXISTS reports_account ON reports (account_id, id)").statement().await?;

    db::query!(
        tx,
        "CREATE TABLE IF NOT EXISTS sweeps (
           id INTEGER PRIMARY KEY,
           ran_ms INTEGER NOT NULL,
           marked INTEGER NOT NULL
         )"
    )
    .statement()
    .await?;

    Ok(())
}
