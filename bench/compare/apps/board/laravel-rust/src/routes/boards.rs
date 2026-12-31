use laravel::auth::Authenticate;
use laravel::prelude::*;
use serde_json::json;

use crate::http::guards::ActorHeader;
use crate::http::handlers::{boards, tasks};

pub fn routes(route: &mut Router) {
    route.get("/ping", async || Json(json!({ "ok": true })));

    route.middleware(Authenticate::via::<ActorHeader>()).group(|route| {
        route.get("/boards/{board}", boards::show);
        route.get("/boards/{board}/events", boards::events);
        route.post("/boards/{board}/tasks/{task}", tasks::update);
    });

    route.fallback(async || laravel::abort(404));
}
