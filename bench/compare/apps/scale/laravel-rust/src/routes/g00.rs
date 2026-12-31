use laravel::prelude::*;

use crate::http::handlers::g00;

/// The routes under /g00.
pub fn routes(route: &mut Router) {
    route.post("/g00/s000/{id}", g00::s000::adjust);
    route.post("/g00/s001/{id}", g00::s001::adjust);
    route.post("/g00/s002/{id}", g00::s002::adjust);
}
