use laravel::Application;
use laravel::config::mail::MailerConfig;
use laravel::foundation::ApplicationBuilder;

use crate::config::smtp::Smtp;
use crate::http::errors;
use crate::mail::smtp::SmtpTransport;
use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_config(|config, _| {
            // The framework has no SMTP transport of its own; `MAIL_MAILER=smtp` selects this app's.
            config.mail.add_mailer("smtp", MailerConfig::custom("smtp"));
        })
        .with_services(|app| {
            app.mail().extend("smtp", async |app, _mailer| {
                let smtp = app.config().section::<Smtp>();

                Ok(SmtpTransport { host: smtp.host.clone(), port: smtp.port })
            });
        })
        .with_routing(|routing, _| {
            // Neither `web` nor `api`: no session, no CSRF check, no `/api` prefix. The caller is a header.
            routing.routes(routes::accounts::routes);
        })
        .with_errors(|handler, _| {
            handler.respond(errors::as_this_api_answers);
        })
}

pub fn create() -> Application {
    configure().create()
}
