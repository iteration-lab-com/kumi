use laravel::prelude::*;

use crate::http::handlers::site;

pub fn routes(route: &mut Router) {
    route.get("/", site::home);
    route.get("/articles/{article}", site::article);
    route.get("/tags/{tag}", site::tag);
    route.get("/search", site::search);

    route.fallback(async || laravel::abort(404));
}
