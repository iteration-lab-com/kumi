pub mod auth;
pub mod board;
pub mod db;
pub mod error;
pub mod hub;

use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;

#[derive(Clone)]
pub struct App {
    pub db: db::Db,
    pub hub: hub::Hub,
}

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
        .route("/boards/{id}", get(board::show))
        .route("/boards/{id}/events", get(board::events))
        .route("/boards/{id}/tasks/{task_id}", post(board::update_task))
        .with_state(App { db, hub: hub::Hub::default() })
}
