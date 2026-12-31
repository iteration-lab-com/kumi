use crate::auth::Actor;
use crate::db::Db;
use crate::error::{AppError, AppJson, AppPath, AppQuery};
use askama::Template;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::{Html, IntoResponse, Response};
use rusqlite::{OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

const MAX_DESCRIPTION: usize = 200;
const MAX_QUANTITY: i64 = 1000;
const MAX_UNIT_PRICE: i64 = 10000000; // bench-edit

#[derive(Serialize)]
pub struct Invoice {
    id: i64,
    status: String,
    total: i64,
    created_ms: i64,
    customer_name: String,
    customer_email: String,
}

#[derive(Serialize)]
pub struct Line {
    id: i64,
    description: String,
    quantity: i64,
    unit_price: i64,
    amount: i64,
}

#[derive(Serialize, Template)]
#[template(path = "invoice.html")]
pub struct InvoicePage {
    invoice: Invoice,
    lines: Vec<Line>,
}

mod filters {
    /// Integer cents as `1,234.50`.
    #[askama::filter_fn]
    pub fn money(cents: &i64, _: &dyn askama::Values) -> askama::Result<String> {
        let units = (cents.unsigned_abs() / 100).to_string();
        let mut out = String::with_capacity(units.len() + units.len() / 3 + 4);
        if *cents < 0 {
            out.push('-');
        }
        for (i, digit) in units.chars().enumerate() {
            if i > 0 && (units.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(digit);
        }
        out.push_str(&format!(".{:02}", cents.unsigned_abs() % 100));
        Ok(out)
    }
}

fn wants_html(headers: &HeaderMap) -> bool {
    headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|accept| accept.contains("text/html"))
}

pub async fn show(State(db): State<Db>, actor: Actor, AppPath(id): AppPath<i64>, headers: HeaderMap) -> Result<Response, AppError> {
    let page = db
        .read(move |conn| {
            let invoice = conn
                .prepare_cached(
                    "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, \
                     customers.name, customers.email \
                     FROM invoices JOIN customers ON customers.id = invoices.customer_id \
                     WHERE invoices.id = ?1 AND invoices.owner_id = ?2",
                )?
                .query_row((id, actor.id), |r| {
                    Ok(Invoice {
                        id: r.get(0)?,
                        status: r.get(1)?,
                        total: r.get(2)?,
                        created_ms: r.get(3)?,
                        customer_name: r.get(4)?,
                        customer_email: r.get(5)?,
                    })
                })
                .optional()?;
            let Some(invoice) = invoice else { return Ok(None) };
            let lines = conn
                .prepare_cached(
                    "SELECT id, description, quantity, unit_price, quantity * unit_price \
                     FROM lines WHERE invoice_id = ?1 ORDER BY id",
                )?
                .query_map([id], |r| {
                    Ok(Line { id: r.get(0)?, description: r.get(1)?, quantity: r.get(2)?, unit_price: r.get(3)?, amount: r.get(4)? })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(InvoicePage { invoice, lines }))
        })
        .await?
        .ok_or(AppError::NotFound)?;
    if wants_html(&headers) { Ok(Html(page.render()?).into_response()) } else { Ok(Json(page).into_response()) }
}

#[derive(Deserialize)]
pub struct ListParams {
    limit: Option<i64>,
}

#[derive(Serialize)]
pub struct ListedInvoice {
    id: i64,
    status: String,
    total: i64,
    created_ms: i64,
    customer_name: String,
}

#[derive(Serialize)]
pub struct InvoiceList {
    invoices: Vec<ListedInvoice>,
}

pub async fn list(State(db): State<Db>, actor: Actor, AppQuery(params): AppQuery<ListParams>) -> Result<Json<InvoiceList>, AppError> {
    let limit = params.limit.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(AppError::Invalid("limit: must be from 1 to 100".into()));
    }
    let invoices = db
        .read(move |conn| {
            conn.prepare_cached(
                "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name \
                 FROM invoices JOIN customers ON customers.id = invoices.customer_id \
                 WHERE invoices.owner_id = ?1 ORDER BY invoices.id DESC LIMIT ?2",
            )?
            .query_map((actor.id, limit), |r| {
                Ok(ListedInvoice { id: r.get(0)?, status: r.get(1)?, total: r.get(2)?, created_ms: r.get(3)?, customer_name: r.get(4)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .await?;
    Ok(Json(InvoiceList { invoices }))
}

#[derive(Deserialize)]
pub struct NewLine {
    description: String,
    quantity: i64,
    unit_price: i64,
}

#[derive(Serialize)]
pub struct AddedLine {
    id: i64,
    line_id: i64,
    total: i64,
}

pub async fn add_line(
    State(db): State<Db>,
    actor: Actor,
    AppPath(id): AppPath<i64>,
    AppJson(line): AppJson<NewLine>,
) -> Result<Json<AddedLine>, AppError> {
    let description = line.description.trim().to_string();
    if !(1..=MAX_DESCRIPTION).contains(&description.chars().count()) {
        return Err(AppError::Invalid(format!("description: must be 1 to {MAX_DESCRIPTION} characters")));
    }
    if !(1..=MAX_QUANTITY).contains(&line.quantity) {
        return Err(AppError::Invalid(format!("quantity: must be from 1 to {MAX_QUANTITY}")));
    }
    if !(0..=MAX_UNIT_PRICE).contains(&line.unit_price) {
        return Err(AppError::Invalid(format!("unit_price: must be from 0 to {MAX_UNIT_PRICE}")));
    }
    db.write(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found: Option<i64> = tx
            .prepare_cached("SELECT id FROM invoices WHERE id = ?1 AND owner_id = ?2")?
            .query_row((id, actor.id), |r| r.get(0))
            .optional()?;
        let Some(id) = found else { return Ok(None) };
        let line_id = tx
            .prepare_cached("INSERT INTO lines (invoice_id, description, quantity, unit_price) VALUES (?1, ?2, ?3, ?4)")?
            .insert((id, &description, line.quantity, line.unit_price))?;
        let total: i64 = tx
            .prepare_cached(
                "UPDATE invoices SET total = (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines \
                 WHERE lines.invoice_id = invoices.id) WHERE id = ?1 RETURNING total",
            )?
            .query_row([id], |r| r.get(0))?;
        tx.commit()?;
        Ok(Some(AddedLine { id, line_id, total }))
    })
    .await?
    .map(Json)
    .ok_or(AppError::NotFound)
}
