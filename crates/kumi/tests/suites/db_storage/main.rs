//! Grouped SQLite, PostgreSQL, migration, seed, join, and storage integration tests.
#[path = "../../pgkit/mod.rs"]
mod pgkit;
#[path = "../../tmpkit/mod.rs"]
mod tmpkit;

mod brownfield_pg;
mod migrate;
mod missed_changes;
#[path = "../../pg_role.rs"]
mod pg_role;
mod pipeline;
mod quick_pg;
mod read_rounds;
mod review3_test_schemas;
mod seed;
mod sql_joins;
mod sqlite_batches;
mod sqlite_cached_pages;
#[path = "../../sqlite_cold.rs"]
mod sqlite_cold;
mod sqlite_wal_torture;
mod start;
mod writes;
