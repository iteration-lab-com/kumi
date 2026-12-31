//! Numbered SQL files in migrations/, compiled into the binary and applied once per database.
use rusqlite::{Connection, TransactionBehavior};

/// Every migration, oldest first. A new file in migrations/ gets a line here.
const MIGRATIONS: &[(&str, &str)] = &[("0001_init.sql", include_str!("../migrations/0001_init.sql"))];

/// Bring a database up to date: apply every migration it has not seen, in order.
/// Each runs in one transaction with foreign keys unenforced (so a table can be rebuilt),
/// and is rolled back if it leaves a row pointing at nothing. Returns the names it applied.
pub fn migrate(conn: &mut Connection) -> Result<Vec<&'static str>, Box<dyn std::error::Error>> {
    conn.execute_batch(
        "PRAGMA foreign_keys=OFF;
         CREATE TABLE IF NOT EXISTS schema_migrations (name TEXT PRIMARY KEY, applied_ms INTEGER NOT NULL);",
    )?;
    let mut applied = Vec::new();
    for (name, sql) in MIGRATIONS {
        let seen: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM schema_migrations WHERE name = ?1)", [name], |r| r.get(0))?;
        if seen {
            continue;
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(sql)?;
        let broken: i64 = tx.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
        if broken > 0 {
            return Err(format!("{name} leaves {broken} rows that point at nothing").into());
        }
        tx.execute("INSERT INTO schema_migrations (name, applied_ms) VALUES (?1, CAST(unixepoch('subsec') * 1000 AS INTEGER))", [name])?;
        tx.commit()?;
        applied.push(*name);
    }
    conn.execute_batch("PRAGMA foreign_keys=ON;")?;
    Ok(applied)
}
