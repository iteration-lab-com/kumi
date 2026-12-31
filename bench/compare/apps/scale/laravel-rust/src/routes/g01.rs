use laravel::prelude::*;

use crate::http::handlers::g01;

/// The routes under /g01.
pub fn routes(route: &mut Router) {
    route.post("/g01/s003/{id}", g01::s003::adjust);
    route.post("/g01/s004/{id}", g01::s004::adjust);
    route.post("/g01/s005/{id}", g01::s005::adjust);
}
