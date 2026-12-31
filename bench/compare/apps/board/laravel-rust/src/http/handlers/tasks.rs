use laravel::config::Section;
use laravel::container::Inject;
use laravel::db;
use laravel::prelude::*;
use laravel::validation::{Sometimes, invalid};
use serde::Serialize;

use crate::config::writes::Writes;
use crate::hub::Hub;

/// A change to a task: a status, a title or both. A field that is sent must be valid, also when it is
/// sent empty. Laravel trims the title before these rules see it.
#[laravel::input]
#[validate(anyone)]
pub struct TaskChange {
    #[validate(required, one_of("todo", "doing", "done"))]
    status: Sometimes<String>,
    #[validate(required, max_length(200))] // bench-edit
    title: Sometimes<String>,
}

#[derive(Serialize, db::FromRow)]
struct Current {
    status: String,
    title: String,
}

#[derive(Serialize)]
pub struct ChangedTask {
    id: i64,
    status: String,
    title: String,
    version: i64,
}

/// Changes a task of a board and adds one to the board's version, in one transaction; then every
/// open page of that board is sent the change.
pub async fn update(
    Params((board_id, task_id)): Params<(i64, i64)>,
    writes: Section<Writes>,
    hub: Inject<Hub>,
    Valid(change): Valid<TaskChange>,
) -> laravel::Result<Response> {
    let (status, title) = (change.status.present().cloned(), change.title.present().cloned());
    if status.is_none() && title.is_none() {
        invalid!(status => "Give a status, a title or both.");
    }
    let connection = match writes.connection.as_deref() {
        Some(name) if !name.is_empty() => db::connection(name)?,
        _ => db::default_connection()?,
    };
    let changed = connection
        .transaction(async |tx| {
            let current: Option<Current> = db::query!(tx, "SELECT status, title FROM tasks WHERE id = {task_id} AND board_id = {board_id}")
                .select_one_as()
                .await?;
            let Some(current) = current else {
                return Ok(None);
            };
            let (status, title) = (status.unwrap_or(current.status), title.unwrap_or(current.title));
            db::query!(tx, "UPDATE tasks SET status = {status}, title = {title} WHERE id = {task_id}")
                .update()
                .await?;
            let version = db::query!(tx, "UPDATE boards SET version = version + 1 WHERE id = {board_id} RETURNING version")
                .scalar::<i64>()
                .await?
                .or_abort(500)?;

            Ok(Some(ChangedTask { id: task_id, status, title, version }))
        })
        .await?
        .or_abort(404)?;

    // The response and the event are the same JSON, serialized once. The transaction has committed.
    let json = serde_json::to_string(&changed)?;
    hub.publish(board_id, json.as_str().into());

    Ok(([("content-type", "application/json")], json).into_response())
}
