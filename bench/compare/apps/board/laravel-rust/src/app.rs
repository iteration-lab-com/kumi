use laravel::Application;
use laravel::foundation::ApplicationBuilder;

use crate::http::errors;
use crate::hub::Hub;
use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_services(|app| {
            app.instance(Hub::default());
        })
        .with_routing(|routing, _| {
            // Neither `web` nor `api`: no session, no CSRF check, no `/api` prefix. The caller is a header.
            routing.routes(routes::boards::routes);
        })
        .with_errors(|handler, _| {
            handler.respond(errors::as_this_api_answers);
        })
}

pub fn create() -> Application {
    configure().create()
}
