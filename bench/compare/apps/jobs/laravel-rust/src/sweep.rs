use laravel::db;

/// Accounts last seen before this are dormant: 30 days before 1790000000000.
const CUT_OFF_MS: i64 = 1_787_408_000_000;

/// Marks the accounts that have not been seen since the cut-off and records how many there were.
pub async fn sweep() -> laravel::Result<()> {
    db::transaction(async |tx| {
        let marked = db::query!(tx, "UPDATE accounts SET dormant = 1 WHERE dormant = 0 AND last_seen_ms < {CUT_OFF_MS}")
            .update()
            .await?;
        let (now, marked) = (crate::now_ms(), i64::try_from(marked).unwrap_or(i64::MAX));
        db::query!(tx, "INSERT INTO sweeps (ran_ms, marked) VALUES ({now}, {marked})")
            .insert()
            .await?;

        Ok(())
    })
    .await
}
