use crate::AppState;
use crate::accounts::Created;
use crate::auth::Actor;
use crate::db::now_ms;
use crate::error::{AppError, AppPath};
use crate::jobs::{self, ReportJob};
use axum::Json;
use axum::extract::State;
use serde::Serialize;

#[derive(Serialize, sqlx::FromRow)]
pub struct Report {
    id: i64,
    status: String,
    orders: Option<i64>,
    total: Option<i64>,
}

/// `POST /accounts/:id/reports`: store a queued report of the caller's own account and queue its job, in one transaction.
pub async fn request(State(state): State<AppState>, actor: Actor, AppPath(account_id): AppPath<i64>) -> Result<Json<Created>, AppError> {
    if account_id != actor.id {
        return Err(AppError::NotFound);
    }
    let mut tx = state.db.write().await?;
    let account: Option<i64> = sqlx::query_scalar("SELECT id FROM accounts WHERE id = ?").bind(account_id).fetch_optional(&mut *tx).await?;
    if account.is_none() {
        return Err(AppError::NotFound);
    }
    let id = sqlx::query("INSERT INTO reports (account_id, status, queued_ms, runs) VALUES (?, 'queued', ?, 0)")
        .bind(account_id)
        .bind(now_ms())
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
    jobs::enqueue(&mut tx, &ReportJob { report_id: id }).await?;
    tx.commit().await?;
    Ok(Json(Created { id }))
}

/// `GET /reports/:id`: a report of the caller's account.
pub async fn show(State(state): State<AppState>, actor: Actor, AppPath(id): AppPath<i64>) -> Result<Json<Report>, AppError> {
    sqlx::query_as("SELECT id, status, orders, total FROM reports WHERE id = ? AND account_id = ?")
        .bind(id)
        .bind(actor.id)
        .fetch_optional(&state.db.pool)
        .await?
        .map(Json)
        .ok_or(AppError::NotFound)
}
