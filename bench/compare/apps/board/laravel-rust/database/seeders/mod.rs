use laravel::db::{self, seeder};

/// Two users, two boards and four tasks, one with a title that must be escaped: what the tests start from.
#[seeder(default)]
pub async fn two_boards() -> laravel::Result<()> {
    db::query!("INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace')")
        .insert()
        .await?;
    db::query!("INSERT INTO boards (id, name, version) VALUES (1, 'Launch', 0), (2, 'Hiring', 0)")
        .insert()
        .await?;
    db::query!(
        "INSERT INTO tasks (id, board_id, assignee_id, status, title) VALUES \
         (1, 1, 7, 'todo', 'Write <the> plan'), (2, 1, 8, 'doing', 'Book a room'), (3, 1, 7, 'done', 'Pick a date'), (4, 2, 8, 'todo', 'Post the ad')"
    )
    .insert()
    .await?;

    Ok(())
}
