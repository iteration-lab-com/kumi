use laravel::db::{self, AnyTransaction};

/// The tables of ../../schema.sql, statement for statement. A deployed server is handed a database
/// that already has them; the tests build theirs from this migration.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    db::query!(tx, "CREATE TABLE invoices (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(tx, "CREATE TABLE contracts (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(tx, "CREATE TABLE customers (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(tx, "CREATE TABLE products (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(tx, "CREATE TABLE orders (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(tx, "CREATE TABLE payments (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(tx, "CREATE TABLE refunds (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(tx, "CREATE TABLE subscriptions (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(tx, "CREATE TABLE plans (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(tx, "CREATE TABLE credits (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
        .statement()
        .await?;
    db::query!(
        tx,
        "CREATE TABLE ledger (id INTEGER PRIMARY KEY, source TEXT NOT NULL, ref_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX ledger_ref ON ledger (source, ref_id)").statement().await?;

    Ok(())
}
