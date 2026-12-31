pub mod auth;
pub mod db;
pub mod error;
pub mod invoices;

use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;

#[derive(Serialize)]
struct Ping {
    ok: bool,
}

async fn ping() -> Json<Ping> {
    Json(Ping { ok: true })
}

pub fn app(db: db::Db) -> Router {
    Router::new()
        .route("/ping", get(ping))
        .route("/invoices", get(invoices::list))
        .route("/invoices/{id}", get(invoices::show))
        .route("/invoices/{id}/lines", post(invoices::add_line))
        .with_state(db)
}
