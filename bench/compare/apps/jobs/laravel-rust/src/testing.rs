use laravel::Application;
use laravel::foundation::ApplicationBuilder;

/// Create a fresh application for tests.
pub fn create() -> Application {
    configure().create()
}

pub fn configure() -> ApplicationBuilder {
    crate::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_ENV", "testing"),
            ("APP_DEBUG", "true"),
            ("CACHE_STORE", "memory"),
            ("DB_CONNECTION", "sqlite"),
            // Each test builds a database of its own in memory, from the migrations.
            ("DATABASE_URL", "sqlite::memory:"),
            // An in-memory database belongs to one connection, so writes go through the default one too.
            ("DB_WRITE_CONNECTION", ""),
            ("MAIL_MAILER", "log"),
            ("MAIL_FROM_ADDRESS", "welcome@example.com"),
            ("OTEL_SDK_DISABLED", "true"),
            ("QUEUE_CONNECTION", "sync"),
            ("SESSION_DRIVER", "memory"),
        ])
        .refresh_database()
}
