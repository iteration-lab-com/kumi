use laravel::config::Section;
use laravel::db;
use laravel::prelude::*;
use serde::Serialize;

use crate::config::writes::Writes;
use crate::http::guards::Actor;
use crate::jobs::ComputeReport;

#[derive(Serialize)]
pub struct Queued {
    id: i64,
}

/// Stores a report for the caller's own account and queues the job that computes it.
pub async fn store(Authenticated(actor): Authenticated<Actor>, Params(account): Params<i64>, writes: Section<Writes>) -> laravel::Result<Json<Queued>> {
    laravel::abort_if(account != actor.id, 404)?;
    let connection = match writes.connection.as_deref() {
        Some(name) if !name.is_empty() => db::connection(name)?,
        _ => db::default_connection()?,
    };
    let id = connection.transaction(async |tx| queue(tx, account).await).await?.or_abort(404)?;

    Ok(Json(Queued { id }))
}

/// What asking for a report does inside its transaction: the report's row if the account exists, then its job.
pub async fn queue(tx: &mut db::AnyTransaction<'_>, account: i64) -> laravel::Result<Option<i64>> {
    let now = crate::now_ms();
    // One statement finds the account and inserts the report. It writes, so the transaction holds
    // SQLite's one write lock from its first statement: one that read first could not write once
    // another process (the worker) had written.
    let id = db::query!(
        tx,
        "INSERT INTO reports (account_id, status, queued_ms, runs) \
         SELECT id, 'queued', {now}, 0 FROM accounts WHERE id = {account} RETURNING id"
    )
    .insert_returning_id()
    .await?;
    let Some(id) = id else {
        return Ok(None);
    };

    ComputeReport { report_id: id }.dispatch().await?;

    Ok(Some(id))
}

#[derive(Serialize, db::FromRow)]
pub struct Report {
    id: i64,
    status: String,
    orders: Option<i64>,
    total: Option<i64>,
}

/// A report of the caller's account.
pub async fn show(Authenticated(actor): Authenticated<Actor>, Params(id): Params<i64>) -> laravel::Result<Json<Report>> {
    let owner = actor.id;
    let report: Report = db::query!("SELECT id, status, orders, total FROM reports WHERE id = {id} AND account_id = {owner}")
        .select_one_as()
        .await?
        .or_abort(404)?;

    Ok(Json(report))
}
