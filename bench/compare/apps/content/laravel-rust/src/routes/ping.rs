use laravel::prelude::*;
use serde_json::json;

/// For monitors, outside the `web` group: no session and no cookie for a health check.
pub fn routes(route: &mut Router) {
    route.get("/ping", async || Json(json!({ "ok": true })));
}
