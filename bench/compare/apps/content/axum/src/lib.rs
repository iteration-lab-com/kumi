pub mod db;
pub mod error;
pub mod site;
pub mod views;

use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use tower_http::services::ServeDir;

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
        .route("/", get(site::home))
        .route("/articles/{slug}", get(site::article))
        .route("/tags/{slug}", get(site::tag))
        .route("/search", get(site::search))
        .nest_service("/assets", ServeDir::new("assets"))
        .fallback(site::not_found)
        .with_state(db)
}
