//! The g00 domain: its endpoints, one module each.
mod s000;
mod s001;
mod s002;

use axum::Router;
use axum::routing::post;
use common::db::Db;

/// The routes under /g00.
pub fn routes() -> Router<Db> {
    Router::new()
        .route("/g00/s000/{id}", post(s000::adjust))
        .route("/g00/s001/{id}", post(s001::adjust))
        .route("/g00/s002/{id}", post(s002::adjust))
}
