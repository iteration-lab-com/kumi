use crate::App;
use crate::auth::Actor;
use crate::error::{AppError, AppJson, AppPath};
use askama::Template;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use rusqlite::{OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;
use tokio_stream::{Stream, StreamExt};

const STATUSES: [&str; 3] = ["todo", "doing", "done"];
const MAX_TITLE: usize = 200; // bench-edit

#[derive(Serialize)]
pub struct Board {
    id: i64,
    name: String,
    version: i64,
}

#[derive(Serialize)]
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

#[derive(Template)]
#[template(path = "board.html")]
struct BoardPage<'a> {
    board: &'a Board,
    columns: Vec<(&'static str, Vec<&'a Task>)>,
}

fn wants_html(headers: &HeaderMap) -> bool {
    headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|accept| accept.contains("text/html"))
}

pub async fn show(State(app): State<App>, _: Actor, AppPath(id): AppPath<i64>, headers: HeaderMap) -> Result<Response, AppError> {
    let found = app
        .db
        .read(move |conn| {
            let board = conn
                .prepare_cached("SELECT id, name, version FROM boards WHERE id = ?1")?
                .query_row([id], |r| Ok(Board { id: r.get(0)?, name: r.get(1)?, version: r.get(2)? }))
                .optional()?;
            let Some(board) = board else { return Ok(None) };
            let tasks = conn
                .prepare_cached(
                    "SELECT tasks.id, tasks.status, tasks.title, users.name \
                     FROM tasks JOIN users ON users.id = tasks.assignee_id \
                     WHERE tasks.board_id = ?1 ORDER BY tasks.id",
                )?
                .query_map([id], |r| Ok(Task { id: r.get(0)?, status: r.get(1)?, title: r.get(2)?, assignee_name: r.get(3)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(BoardWithTasks { board, tasks }))
        })
        .await?
        .ok_or(AppError::NotFound)?;
    if !wants_html(&headers) {
        return Ok(Json(found).into_response());
    }
    let columns = STATUSES.iter().map(|status| (*status, found.tasks.iter().filter(|task| task.status == *status).collect())).collect();
    Ok(Html(BoardPage { board: &found.board, columns }.render()?).into_response())
}

/// The event stream the page opens: one event per change of a task of this board.
pub async fn events(State(app): State<App>, _: Actor, AppPath(id): AppPath<i64>) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, AppError> {
    // Subscribed before the board is looked up: no change after this answer can be missed.
    let changes = app.hub.subscribe(id);
    let exists = app.db.read(move |conn| conn.prepare_cached("SELECT 1 FROM boards WHERE id = ?1")?.exists([id])).await?;
    if !exists {
        return Err(AppError::NotFound);
    }
    let stream = BroadcastStream::new(changes).map(|change| {
        Ok(match change {
            Ok(change) => Event::default().data(change),
            // This watcher fell further behind than the channel holds: the page loads the board again.
            Err(BroadcastStreamRecvError::Lagged(_)) => Event::default().event("reload").data("behind"),
        })
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[derive(Deserialize)]
pub struct TaskChange {
    status: Option<String>,
    title: Option<String>,
}

#[derive(Serialize)]
pub struct ChangedTask {
    id: i64,
    status: String,
    title: String,
    version: i64,
}

pub async fn update_task(
    State(app): State<App>,
    _: Actor,
    AppPath((board_id, task_id)): AppPath<(i64, i64)>,
    AppJson(change): AppJson<TaskChange>,
) -> Result<Response, AppError> {
    let title = change.title.map(|title| title.trim().to_string());
    if change.status.is_none() && title.is_none() {
        return Err(AppError::Invalid("give a status, a title or both".into()));
    }
    if change.status.as_deref().is_some_and(|status| !STATUSES.contains(&status)) {
        return Err(AppError::Invalid(format!("status: must be one of {}", STATUSES.join(", "))));
    }
    if title.as_ref().is_some_and(|title| !(1..=MAX_TITLE).contains(&title.chars().count())) {
        return Err(AppError::Invalid(format!("title: must be 1 to {MAX_TITLE} characters")));
    }
    let changed = app
        .db
        .write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let task: Option<(String, String)> = tx
                .prepare_cached("SELECT status, title FROM tasks WHERE id = ?1 AND board_id = ?2")?
                .query_row((task_id, board_id), |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((old_status, old_title)) = task else { return Ok(None) };
            let (status, title) = (change.status.unwrap_or(old_status), title.unwrap_or(old_title));
            tx.prepare_cached("UPDATE tasks SET status = ?1, title = ?2 WHERE id = ?3")?.execute((&status, &title, task_id))?;
            let version: i64 =
                tx.prepare_cached("UPDATE boards SET version = version + 1 WHERE id = ?1 RETURNING version")?.query_row([board_id], |r| r.get(0))?;
            tx.commit()?;
            Ok(Some(ChangedTask { id: task_id, status, title, version }))
        })
        .await?
        .ok_or(AppError::NotFound)?;
    // The response and the event are the same JSON, serialized once.
    let json = serde_json::to_string(&changed).map_err(|e| AppError::Internal(e.to_string()))?;
    app.hub.publish(board_id, json.as_str().into());
    Ok(([(header::CONTENT_TYPE, "application/json")], json).into_response())
}
