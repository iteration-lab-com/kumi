//! The g01 domain: its endpoints, one module each.
mod s003;
mod s004;
mod s005;

use axum::Router;
use axum::routing::post;
use common::db::Db;

/// The routes under /g01.
pub fn routes() -> Router<Db> {
    Router::new()
        .route("/g01/s003/{id}", post(s003::adjust))
        .route("/g01/s004/{id}", post(s004::adjust))
        .route("/g01/s005/{id}", post(s005::adjust))
}
