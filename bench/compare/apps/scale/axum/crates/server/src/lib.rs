//! The whole app: `GET /ping` and every domain's routes.
use axum::routing::get;
use axum::{Json, Router};
use common::db::Db;
use serde::Serialize;

#[derive(Serialize)]
struct Ping {
    ok: bool,
}

async fn ping() -> Json<Ping> {
    Json(Ping { ok: true })
}

pub fn routes() -> Router<Db> {
    Router::new()
        .route("/ping", get(ping))
        .merge(g00::routes())
        .merge(g01::routes())
}

pub fn app(db: Db) -> Router {
    routes().with_state(db)
}
