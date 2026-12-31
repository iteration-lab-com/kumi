use laravel::db::{self, AnyTransaction};

/// The tables of ../../schema.sql, statement for statement. A deployed server is handed a database
/// that already has them; the tests build theirs from this migration.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    db::query!(
        tx,
        "CREATE TABLE users (
           id INTEGER PRIMARY KEY,
           email TEXT NOT NULL UNIQUE,
           name TEXT NOT NULL
         )"
    )
    .statement()
    .await?;

    db::query!(
        tx,
        "CREATE TABLE boards (
           id INTEGER PRIMARY KEY,
           name TEXT NOT NULL,
           version INTEGER NOT NULL
         )"
    )
    .statement()
    .await?;

    db::query!(
        tx,
        "CREATE TABLE tasks (
           id INTEGER PRIMARY KEY,
           board_id INTEGER NOT NULL REFERENCES boards (id),
           assignee_id INTEGER NOT NULL REFERENCES users (id),
           status TEXT NOT NULL,
           title TEXT NOT NULL
         )"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX tasks_board ON tasks (board_id, id)").statement().await?;

    Ok(())
}
