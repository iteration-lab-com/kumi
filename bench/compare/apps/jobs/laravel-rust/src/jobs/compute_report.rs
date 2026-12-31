use laravel::db;
use laravel::prelude::*;
use laravel::queue::{Queueable, job};

/// Computes a report: the number of the account's orders and their sum.
#[derive(Queueable)]
pub struct ComputeReport {
    pub report_id: i64,
}

#[derive(db::FromRow)]
struct Orders {
    orders: i64,
    total: i64,
}

#[job]
impl ComputeReport {
    async fn handle(self) -> laravel::Result<()> {
        let id = self.report_id;

        db::transaction(async |tx| {
            // The transaction's first statement writes, so it holds SQLite's one write lock from here on:
            // a transaction that read first could not write once another process had written.
            let account = db::query!(tx, "UPDATE reports SET runs = runs + 1 WHERE id = {id} RETURNING account_id")
                .scalar::<i64>()
                .await?
                .or_abort(404)?;
            let found: Orders = db::query!(
                tx,
                "SELECT COUNT(*) AS orders, COALESCE(SUM(amount), 0) AS total FROM orders WHERE account_id = {account}"
            )
            .select_one_as()
            .await?
            .or_abort(500)?;
            let now = crate::now_ms();
            db::query!(
                tx,
                "UPDATE reports SET orders = {found.orders}, total = {found.total}, status = 'done', done_ms = {now} WHERE id = {id}"
            )
            .update()
            .await?;

            Ok(())
        })
        .await
    }
}
