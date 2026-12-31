use laravel::container::Inject;
use laravel::db;
use laravel::http::sse::{Event, EventStream};
use laravel::prelude::*;
use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;

use crate::hub::Hub;

const STATUSES: [&str; 3] = ["todo", "doing", "done"];

#[derive(Serialize, db::FromRow)]
pub struct Board {
    id: i64,
    name: String,
    version: i64,
}

#[derive(Serialize, db::FromRow)]
pub struct Task {
    id: i64,
    status: String,
    title: String,
    assignee_name: String,
}

#[derive(Serialize)]
pub struct BoardWithTasks {
    board: Board,
    tasks: Vec<Task>,
}

#[derive(Serialize)]
struct Column<'a> {
    status: &'static str,
    tasks: Vec<&'a Task>,
}

#[derive(Serialize)]
struct BoardPage<'a> {
    board: &'a Board,
    columns: Vec<Column<'a>>,
}

/// The board with its tasks: as a page that follows changes for a browser, as JSON for a client that asks for it.
pub async fn show(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    let board: Board = db::query!("SELECT id, name, version FROM boards WHERE id = {id}")
        .select_one_as()
        .await?
        .or_abort(404)?;
    let tasks = db::query!(
        "SELECT tasks.id, tasks.status, tasks.title, users.name AS assignee_name \
         FROM tasks JOIN users ON users.id = tasks.assignee_id \
         WHERE tasks.board_id = {id} ORDER BY tasks.id"
    )
    .select_as::<Task>()
    .await?;
    let found = BoardWithTasks { board, tasks };

    if request.wants_json() {
        return Ok(Json(found).into_response());
    }

    let columns = STATUSES
        .iter()
        .map(|status| Column { status, tasks: found.tasks.iter().filter(|task| task.status == *status).collect() })
        .collect();

    Ok(view("boards.show", BoardPage { board: &found.board, columns }).into_response())
}

/// The event stream the page opens: one `update` event per change of a task of this board.
pub async fn events(Params(id): Params<i64>, hub: Inject<Hub>) -> laravel::Result<EventStream> {
    // Subscribed before the board is looked up: no change after this answer can be missed.
    let mut changes = hub.subscribe(id);
    db::query!("SELECT id FROM boards WHERE id = {id}").scalar::<i64>().await?.or_abort(404)?;

    Ok(EventStream::channel(async move |sender| {
        loop {
            match changes.recv().await {
                Ok(change) => sender.send(change.to_string()).await?,
                // This watcher fell further behind than the channel holds: the page loads the board again.
                Err(RecvError::Lagged(_)) => sender.send(Event::new("reload", "behind")).await?,
                Err(RecvError::Closed) => break,
            }
        }

        Ok(())
    }))
}
