use laravel::config::Section;

/// Where write transactions run.
#[derive(Debug, Clone, Section)]
pub struct Writes {
    /// The name of a connection in `database.rs`, or nothing for the default connection.
    #[env("DB_WRITE_CONNECTION")]
    pub connection: Option<String>,
}
