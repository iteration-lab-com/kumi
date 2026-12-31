use laravel::db;
use laravel::prelude::*;
use laravel::validation::invalid;
use serde::Serialize;

use crate::http::guards::Actor;

#[derive(Serialize, db::FromRow)]
pub struct Invoice {
    id: i64,
    status: String,
    total: i64,
    created_ms: i64,
    customer_name: String,
    customer_email: String,
}

#[derive(Serialize, db::FromRow)]
pub struct Line {
    id: i64,
    description: String,
    quantity: i64,
    unit_price: i64,
    amount: i64,
}

#[derive(Serialize)]
pub struct InvoicePage {
    invoice: Invoice,
    lines: Vec<Line>,
}

/// The invoice with its lines: as a page for a browser, as JSON for a client that asks for it.
pub async fn show(Authenticated(actor): Authenticated<Actor>, Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    let owner = actor.id;
    let invoice: Invoice = db::query!(
        "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, \
         customers.name AS customer_name, customers.email AS customer_email \
         FROM invoices JOIN customers ON customers.id = invoices.customer_id \
         WHERE invoices.id = {id} AND invoices.owner_id = {owner}"
    )
    .select_one_as()
    .await?
    .or_abort(404)?;
    let lines = db::query!(
        "SELECT id, description, quantity, unit_price, quantity * unit_price AS amount \
         FROM lines WHERE invoice_id = {id} ORDER BY id"
    )
    .select_as::<Line>()
    .await?;
    let page = InvoicePage { invoice, lines };

    if request.wants_json() {
        return Ok(Json(page).into_response());
    }

    Ok(view("invoices.show", page).into_response())
}

/// `?limit=`, as text. A `#[laravel::query]` field with a fallback drops a value it cannot read and
/// carries on; this API answers `422` instead, so the handler reads the number itself.
#[laravel::query]
pub struct ListInvoices {
    limit: Option<String>,
}

#[derive(Serialize, db::FromRow)]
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

/// The caller's newest invoices.
pub async fn index(Authenticated(actor): Authenticated<Actor>, Query(list): Query<ListInvoices>) -> laravel::Result<Json<InvoiceList>> {
    let owner = actor.id;
    let limit = match list.limit.as_deref() {
        None => 20,
        Some(text) => match text.parse::<i64>() {
            Ok(limit) if (1..=100).contains(&limit) => limit,
            _ => invalid!(limit => "The limit must be a number from 1 to 100."),
        },
    };
    let invoices = db::query!(
        "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name AS customer_name \
         FROM invoices JOIN customers ON customers.id = invoices.customer_id \
         WHERE invoices.owner_id = {owner} ORDER BY invoices.id DESC LIMIT {limit}"
    )
    .select_as::<ListedInvoice>()
    .await?;

    Ok(Json(InvoiceList { invoices }))
}
