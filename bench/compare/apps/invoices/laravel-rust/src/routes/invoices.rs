use laravel::auth::Authenticate;
use laravel::prelude::*;
use serde_json::json;

use crate::http::guards::ActorHeader;
use crate::http::handlers::{invoices, lines};

pub fn routes(route: &mut Router) {
    route.get("/ping", async || Json(json!({ "ok": true })));

    route.middleware(Authenticate::via::<ActorHeader>()).group(|route| {
        route.get("/invoices", invoices::index);
        route.get("/invoices/{invoice}", invoices::show);
        route.post("/invoices/{invoice}/lines", lines::store);
    });

    route.fallback(async || laravel::abort(404));
}
