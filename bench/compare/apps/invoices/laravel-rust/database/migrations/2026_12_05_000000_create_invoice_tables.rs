use laravel::db::{self, AnyTransaction};

/// The tables of ../../schema.sql, statement for statement. A deployed server is handed a database
/// that already has them; the tests build theirs from this migration.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    db::query!(
        tx,
        "CREATE TABLE users (
           id INTEGER PRIMARY KEY,
           email TEXT NOT NULL UNIQUE,
           name TEXT NOT NULL
         )"
    )
    .statement()
    .await?;

    db::query!(
        tx,
        "CREATE TABLE customers (
           id INTEGER PRIMARY KEY,
           owner_id INTEGER NOT NULL REFERENCES users (id),
           name TEXT NOT NULL,
           email TEXT NOT NULL
         )"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX customers_owner ON customers (owner_id, id)").statement().await?;

    db::query!(
        tx,
        "CREATE TABLE invoices (
           id INTEGER PRIMARY KEY,
           owner_id INTEGER NOT NULL REFERENCES users (id),
           customer_id INTEGER NOT NULL REFERENCES customers (id),
           status TEXT NOT NULL,
           total INTEGER NOT NULL,
           created_ms INTEGER NOT NULL
         )"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX invoices_owner ON invoices (owner_id, id)").statement().await?;

    db::query!(
        tx,
        "CREATE TABLE lines (
           id INTEGER PRIMARY KEY,
           invoice_id INTEGER NOT NULL REFERENCES invoices (id),
           description TEXT NOT NULL,
           quantity INTEGER NOT NULL,
           unit_price INTEGER NOT NULL
         )"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX lines_invoice ON lines (invoice_id)").statement().await?;

    Ok(())
}
