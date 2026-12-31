mod app;
pub mod config;
mod console;
pub mod http;
pub mod jobs;
pub mod mail;
pub mod routes;
#[path = "../database/seeders/mod.rs"]
pub mod seeders;
pub mod sweep;
pub mod testing;

pub use app::{configure, create};

/// The server's clock, as the rows keep it: Unix milliseconds.
pub fn now_ms() -> i64 {
    laravel::now().timestamp().as_millisecond()
}
