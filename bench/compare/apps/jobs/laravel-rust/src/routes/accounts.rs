use laravel::auth::Authenticate;
use laravel::prelude::*;
use serde_json::json;

use crate::http::guards::ActorHeader;
use crate::http::handlers::{reports, signups};

pub fn routes(route: &mut Router) {
    route.get("/ping", async || Json(json!({ "ok": true })));
    route.post("/signups", signups::store);

    route.middleware(Authenticate::via::<ActorHeader>()).group(|route| {
        route.post("/accounts/{account}/reports", reports::store);
        route.get("/reports/{report}", reports::show);
    });

    route.fallback(async || laravel::abort(404));
}
