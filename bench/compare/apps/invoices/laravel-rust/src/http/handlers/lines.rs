use laravel::config::Section;
use laravel::db;
use laravel::prelude::*;
use serde::Serialize;

use crate::config::writes::Writes;
use crate::http::guards::Actor;

/// A new line of an invoice. Laravel trims the description before these rules see it.
#[laravel::input]
#[validate(anyone)]
pub struct NewLine {
    #[validate(required, max_length(200))]
    description: String,
    #[validate(required, min_value(1), max_value(1000))]
    quantity: i64,
    #[validate(required, min_value(0), max_value(10000000))] // bench-edit
    unit_price: i64,
}

#[derive(Serialize)]
pub struct AddedLine {
    id: i64,
    line_id: i64,
    total: i64,
}

/// Adds a line to one of the caller's invoices and brings the invoice's total up to date, in one transaction.
pub async fn store(
    Authenticated(actor): Authenticated<Actor>,
    Params(id): Params<i64>,
    writes: Section<Writes>,
    Valid(line): Valid<NewLine>,
) -> laravel::Result<Json<AddedLine>> {
    let owner = actor.id;
    let connection = match writes.connection.as_deref() {
        Some(name) if !name.is_empty() => db::connection(name)?,
        _ => db::default_connection()?,
    };
    let added = connection
        .transaction(async |tx| {
            let found = db::query!(tx, "SELECT id FROM invoices WHERE id = {id} AND owner_id = {owner}")
                .scalar::<i64>()
                .await?;
            if found.is_none() {
                return Ok(None);
            }
            let line_id = db::query!(
                tx,
                "INSERT INTO lines (invoice_id, description, quantity, unit_price) \
                 VALUES ({id}, {line.description}, {line.quantity}, {line.unit_price}) RETURNING id"
            )
            .insert_returning_id()
            .await?
            .or_abort(500)?;
            let total = db::query!(
                tx,
                "UPDATE invoices SET total = (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines \
                 WHERE lines.invoice_id = invoices.id) WHERE id = {id} RETURNING total"
            )
            .scalar::<i64>()
            .await?
            .or_abort(500)?;

            Ok(Some(AddedLine { id, line_id, total }))
        })
        .await?
        .or_abort(404)?;

    Ok(Json(added))
}
