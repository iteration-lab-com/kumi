use laravel::config::database::{ConnectionConfig, Database};
use laravel::config::{self, Env};

#[config::section]
fn database(env: &Env) -> Database {
    let mut database = Database::from_env(env);

    database
        .add_connection("sqlite", ConnectionConfig::new("sqlite://storage/app/database.sqlite?mode=rwc"))
        .apply_env(env);

    // SQLite allows one writer at a time. A second connection to the same file with a pool of one
    // queues the write transactions in the application, so they never collide on the file's lock.
    // `DB_WRITE_CONNECTION=writer` sends them there (src/config/writes.rs).
    if let Some(url) = env.get::<String>("DATABASE_URL") {
        database.add_connection("writer", ConnectionConfig::new(url).max_connections(1));
    }

    database
}
