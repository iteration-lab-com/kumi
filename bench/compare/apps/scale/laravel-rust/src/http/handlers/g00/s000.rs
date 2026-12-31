//! `POST /g00/s000/{id}`: adjust a row in `invoices` and post the change to the ledger.
use laravel::config::Section;
use laravel::db;
use laravel::prelude::*;
use serde::Serialize;

use crate::config::writes::Writes;
use crate::http::errors::ZeroAmount;
use crate::http::guards::Actor;

/// The change. The note may be empty, which Laravel's middleware hands over as nothing.
#[laravel::input]
#[validate(anyone)]
pub struct Adjustment {
    #[validate(required, min_value(-1000), max_value(100000))] // bench-edit
    amount: i64,
    #[validate(present, max_length(200))]
    note: Option<String>,
}

#[derive(db::FromRow)]
struct Row {
    id: i64,
    amount: i64,
}

#[derive(Serialize)]
pub struct Adjusted {
    id: i64,
    total: i64,
    entries: i64,
}

pub async fn adjust(
    Authenticated(actor): Authenticated<Actor>,
    Params(id): Params<i64>,
    writes: Section<Writes>,
    Valid(input): Valid<Adjustment>,
) -> laravel::Result<Json<Adjusted>> {
    if input.amount == 0 {
        return Err(ZeroAmount.into());
    }
    let (owner, note) = (actor.id, input.note.unwrap_or_default());
    let connection = match writes.connection.as_deref() {
        Some(name) if !name.is_empty() => db::connection(name)?,
        _ => db::default_connection()?,
    };
    let adjusted = connection
        .transaction(async |tx| {
            let row: Option<Row> = db::query!(tx, "SELECT id, amount FROM invoices WHERE id = {id} AND owner_id = {owner}")
                .select_one_as()
                .await?;
            let Some(row) = row else {
                return Ok(None);
            };
            let total = row.amount.saturating_add(input.amount);
            db::query!(tx, "UPDATE invoices SET amount = {total} WHERE id = {row.id}").update().await?;
            db::query!(
                tx,
                "INSERT INTO ledger (source, ref_id, amount, note) VALUES ('invoices', {row.id}, {input.amount}, {note})"
            )
            .insert()
            .await?;
            let entries = db::query!(tx, "SELECT COUNT(*) FROM ledger WHERE source = 'invoices' AND ref_id = {row.id}")
                .scalar::<i64>()
                .await?
                .unwrap_or(0);

            Ok(Some(Adjusted { id: row.id, total, entries }))
        })
        .await?
        .or_abort(404)?;

    Ok(Json(adjusted))
}
