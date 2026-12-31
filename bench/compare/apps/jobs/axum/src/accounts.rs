use crate::AppState;
use crate::db::now_ms;
use crate::error::{AppError, AppJson};
use crate::jobs::{self, WelcomeJob};
use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

const MAX_EMAIL: usize = 200; // bench-edit
const MAX_NAME: usize = 100;

#[derive(Deserialize)]
pub struct Signup {
    email: String,
    name: String,
}

#[derive(Serialize)]
pub struct Created {
    pub id: i64,
}

/// The email trimmed and in lower case, the name trimmed, or why they are refused.
fn checked(input: &Signup) -> Result<(String, &str), AppError> {
    let email = input.email.trim().to_lowercase();
    let name = input.name.trim();
    if !(3..=MAX_EMAIL).contains(&email.chars().count()) {
        return Err(AppError::Invalid(format!("email: must be 3 to {MAX_EMAIL} characters")));
    }
    if !matches!(email.split_once('@'), Some((local, domain)) if !local.is_empty() && !domain.is_empty() && !domain.contains('@')) {
        return Err(AppError::Invalid("email: must contain exactly one @ with text on both sides".into()));
    }
    if !(1..=MAX_NAME).contains(&name.chars().count()) {
        return Err(AppError::Invalid(format!("name: must be 1 to {MAX_NAME} characters")));
    }
    Ok((email, name))
}

/// `POST /signups`: store the account and queue its welcome mail, in one transaction.
pub async fn signup(State(state): State<AppState>, AppJson(input): AppJson<Signup>) -> Result<Json<Created>, AppError> {
    let (email, name) = checked(&input)?;
    let mut tx = state.db.write().await?;
    let taken: Option<i64> = sqlx::query_scalar("SELECT id FROM accounts WHERE email = ?").bind(&email).fetch_optional(&mut *tx).await?;
    if taken.is_some() {
        return Err(AppError::Taken);
    }
    let now = now_ms();
    let id = sqlx::query("INSERT INTO accounts (email, name, created_ms, last_seen_ms, welcomed, dormant) VALUES (?, ?, ?, ?, 0, 0)")
        .bind(&email)
        .bind(name)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
    jobs::enqueue(&mut tx, &WelcomeJob { account_id: id }).await?;
    tx.commit().await?;
    Ok(Json(Created { id }))
}
