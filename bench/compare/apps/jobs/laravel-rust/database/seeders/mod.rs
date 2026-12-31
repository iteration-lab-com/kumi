use laravel::db::{self, seeder};

/// What the tests start from: three accounts, the first not yet welcomed, the other two last seen
/// before the sweep's cut-off, and three orders of the first.
#[seeder(default)]
pub async fn three_accounts() -> laravel::Result<()> {
    db::query!(
        "INSERT INTO accounts (id, email, name, created_ms, last_seen_ms, welcomed, dormant) VALUES \
         (7, 'ada@example.com', 'Ada', 1780000000000, 1790000000000, 0, 0), \
         (8, 'grace@example.com', 'Grace', 1780000000000, 1780000000000, 1, 0), \
         (9, 'linus@example.com', 'Linus', 1780000000000, 1787407999999, 1, 0)"
    )
    .insert()
    .await?;
    db::query!("INSERT INTO orders (id, account_id, amount) VALUES (1, 7, 5000), (2, 7, 10000), (3, 7, 250), (4, 8, 99)")
        .insert()
        .await?;

    Ok(())
}
