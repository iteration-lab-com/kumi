use laravel::Application;
use laravel::foundation::ApplicationBuilder;

use crate::http::views;
use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_routing(|routing, _| {
            routing.web(routes::web::routes).routes(routes::ping::routes);
        })
        .with_views(|engine, _| {
            engine.minijinja(|environment| {
                environment.add_filter("day", views::day);
            });
        })
}

pub fn create() -> Application {
    configure().create()
}
