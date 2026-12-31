//! The whole app: `GET /ping` and every domain's routes, behind the guard that reads the caller.
pub mod g00;
pub mod g01;

use laravel::auth::Authenticate;
use laravel::prelude::*;
use serde_json::json;

use crate::http::guards::ActorHeader;

pub fn routes(route: &mut Router) {
    route.get("/ping", async || Json(json!({ "ok": true })));

    route.middleware(Authenticate::via::<ActorHeader>()).group(|route| {
        g00::routes(route);
        g01::routes(route);
    });

    route.fallback(async || laravel::abort(404));
}
