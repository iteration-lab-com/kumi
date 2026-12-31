pub mod accounts;
pub mod auth;
pub mod db;
pub mod error;
pub mod jobs;
pub mod reports;

use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;

#[derive(Clone)]
pub struct AppState {
    pub db: db::Db,
}

#[derive(Serialize)]
struct Pong {
    ok: bool,
}

async fn ping() -> Json<Pong> {
    Json(Pong { ok: true })
}

pub fn app(db: db::Db) -> Router {
    Router::new()
        .route("/ping", get(ping))
        .route("/signups", post(accounts::signup))
        .route("/accounts/{id}/reports", post(reports::request))
        .route("/reports/{id}", get(reports::show))
        .with_state(AppState { db })
}
