//! `POST /g00/s000/{id}`: adjust a row in `invoices` and post the change to the ledger.
use axum::Json;
use axum::extract::State;
use common::auth::Actor;
use common::db::Db;
use common::error::{AppError, AppJson, AppPath};
use rusqlite::{OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

const MIN_AMOUNT: i64 = -1000;
const MAX_AMOUNT: i64 = 100000; // bench-edit
const MAX_NOTE: usize = 200;

#[derive(Deserialize)]
pub struct Adjustment {
    amount: i64,
    note: String,
}

#[derive(Serialize)]
pub struct Adjusted {
    id: i64,
    total: i64,
    entries: i64,
}

pub async fn adjust(
    State(db): State<Db>,
    actor: Actor,
    AppPath(id): AppPath<i64>,
    AppJson(input): AppJson<Adjustment>,
) -> Result<Json<Adjusted>, AppError> {
    if !(MIN_AMOUNT..=MAX_AMOUNT).contains(&input.amount) {
        return Err(AppError::Invalid(format!("amount: must be from {MIN_AMOUNT} to {MAX_AMOUNT}")));
    }
    if input.note.chars().count() > MAX_NOTE {
        return Err(AppError::Invalid(format!("note: must be at most {MAX_NOTE} characters")));
    }
    if input.amount == 0 {
        return Err(AppError::ZeroAmount);
    }
    db.write(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(i64, i64)> = tx
            .prepare_cached("SELECT id, amount FROM invoices WHERE id = ?1 AND owner_id = ?2")?
            .query_row((id, actor.id), |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((id, amount)) = row else { return Ok(None) };
        let total = amount.saturating_add(input.amount);
        tx.prepare_cached("UPDATE invoices SET amount = ?1 WHERE id = ?2")?.execute((total, id))?;
        tx.prepare_cached("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('invoices', ?1, ?2, ?3)")?
            .execute((id, input.amount, &input.note))?;
        let entries: i64 =
            tx.prepare_cached("SELECT COUNT(*) FROM ledger WHERE source = 'invoices' AND ref_id = ?1")?.query_row([id], |r| r.get(0))?;
        tx.commit()?;
        Ok(Some(Adjusted { id, total, entries }))
    })
    .await?
    .map(Json)
    .ok_or(AppError::NotFound)
}

#[cfg(test)]
mod tests {
    use testkit::{StatusCode, TestApp, json};

    #[tokio::test]
    async fn adds_and_posts() {
        let t = TestApp::new(crate::routes(), "INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
        let (status, body) = t.post("/g00/s000/1", Some(7), json!({"amount": 50, "note": "a"})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{"id":1,"total":150,"entries":1}"#);
        assert_eq!(t.value("SELECT amount FROM invoices WHERE id = 1"), 150);
    }

    #[tokio::test]
    async fn hides_other_owners() {
        let t = TestApp::new(crate::routes(), "INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
        let (status, body) = t.post("/g00/s000/1", Some(7), json!({"amount": 50, "note": "a"})).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.contains(r#""error":"not_found""#), "{body}");
    }

    #[tokio::test]
    async fn rejects_a_zero_change() {
        let t = TestApp::new(crate::routes(), "INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
        let (status, body) = t.post("/g00/s000/1", Some(7), json!({"amount": 0, "note": "a"})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(body.contains(r#""error":"zero_amount""#), "{body}");
    }
}
