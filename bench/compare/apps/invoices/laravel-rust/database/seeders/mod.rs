use laravel::db::{self, seeder};

/// Two users with a customer each, three invoices and three lines: what the tests start from.
#[seeder(default)]
pub async fn two_users() -> laravel::Result<()> {
    db::query!("INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace')")
        .insert()
        .await?;
    db::query!(
        "INSERT INTO customers (id, owner_id, name, email) VALUES \
         (1, 7, 'Northwind <Ltd>', 'n@example.com'), (2, 8, 'Contoso', 'c@example.com')"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES \
         (1, 7, 1, 'sent', 153450, 1790000001000), (2, 8, 2, 'draft', 500, 1790000002000), (3, 7, 1, 'draft', 0, 1790000003000)"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO lines (id, invoice_id, description, quantity, unit_price) VALUES \
         (5, 1, 'Design', 2, 15000), (6, 1, 'Build', 1, 123450), (7, 2, 'Hosting', 1, 500)"
    )
    .insert()
    .await?;

    Ok(())
}
