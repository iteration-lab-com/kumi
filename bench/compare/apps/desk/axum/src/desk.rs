use askama::Template;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response, Sse, sse::Event},
    routing::{get, post},
};
use deadpool_sqlite::{Config, Hook, HookError, Pool, Runtime};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Notify, broadcast};
use tokio_stream::{StreamExt, wrappers::BroadcastStream};

const MAX_REPLY_LEN: usize = 2000; // bench-edit

#[derive(Clone)]
pub struct AppState {
    pub readers: Pool,
    pub writer: Pool,
    pub hub: Arc<TicketHub>,
    pub notify: Arc<Notify>,
}

#[derive(Default)]
pub struct TicketHub {
    channels: Mutex<HashMap<i64, broadcast::Sender<String>>>,
}

impl TicketHub {
    pub fn subscribe(&self, ticket_id: i64) -> broadcast::Receiver<String> {
        let mut map = self.channels.lock().unwrap();
        let tx = map.entry(ticket_id).or_insert_with(|| broadcast::channel(64).0);
        tx.subscribe()
    }

    pub fn publish(&self, ticket_id: i64, body: String) {
        let mut map = self.channels.lock().unwrap();
        if let Some(tx) = map.get(&ticket_id) {
            if tx.send(body).is_err() {
                map.remove(&ticket_id);
            }
        }
    }
}

fn configure_conn(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl AppState {
    pub async fn open(db_path: &str) -> Result<Self, String> {
        let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
        let readers = Config::new(db_path)
            .builder(Runtime::Tokio1)
            .map_err(|e| e.to_string())?
            .max_size(cpus.clamp(4, 16))
            .post_create(Hook::async_fn(|conn, _| {
                Box::pin(async move {
                    conn.interact(|c| configure_conn(c))
                        .await
                        .map_err(|e| HookError::Message(e.to_string().into()))?
                        .map_err(|e| HookError::Message(e.to_string().into()))
                })
            }))
            .build()
            .map_err(|e| e.to_string())?;

        let writer = Config::new(db_path)
            .builder(Runtime::Tokio1)
            .map_err(|e| e.to_string())?
            .max_size(1)
            .post_create(Hook::async_fn(|conn, _| {
                Box::pin(async move {
                    conn.interact(|c| {
                        configure_conn(c)?;
                        c.execute_batch(
                            "CREATE TABLE IF NOT EXISTS desk_jobs (
                                id INTEGER PRIMARY KEY,
                                ticket_id INTEGER NOT NULL,
                                reply_id INTEGER NOT NULL UNIQUE,
                                done_ms INTEGER
                            );
                            CREATE INDEX IF NOT EXISTS idx_desk_jobs_pending ON desk_jobs(id) WHERE done_ms IS NULL;",
                        )
                    })
                    .await
                    .map_err(|e| HookError::Message(e.to_string().into()))?
                    .map_err(|e| HookError::Message(e.to_string().into()))
                })
            }))
            .build()
            .map_err(|e| e.to_string())?;

        // Force writer init so desk_jobs table exists immediately.
        let _ = writer.get().await.map_err(|e| e.to_string())?;

        Ok(Self {
            readers,
            writer,
            hub: Arc::new(TicketHub::default()),
            notify: Arc::new(Notify::new()),
        })
    }
}

pub fn run_job_batch(conn: &mut rusqlite::Connection, limit: i64) -> rusqlite::Result<usize> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let pending: Vec<(i64, i64, i64)> = {
        let mut st = tx.prepare_cached("SELECT id, ticket_id, reply_id FROM desk_jobs WHERE done_ms IS NULL ORDER BY id LIMIT ?1")?;
        st.query_map(params![limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    if pending.is_empty() {
        return Ok(0);
    }
    let now = now_ms();
    {
        let mut lookup = tx.prepare_cached(
            "SELECT users.email, authors.role
             FROM replies
             JOIN tickets ON tickets.id = replies.ticket_id
             JOIN users ON users.id = tickets.customer_id
             JOIN users AS authors ON authors.id = replies.author_id
             WHERE replies.id = ?1 AND replies.ticket_id = ?2",
        )?;
        let mut insert = tx.prepare_cached(
            "INSERT INTO notifications (ticket_id, reply_id, recipient_email, sent_ms)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(reply_id) DO NOTHING",
        )?;
        let mut done = tx.prepare_cached("UPDATE desk_jobs SET done_ms = ?1 WHERE id = ?2")?;
        for (job_id, ticket_id, reply_id) in &pending {
            let target: Option<(String, String)> = match lookup.query_row(params![reply_id, ticket_id], |r| Ok((r.get(0)?, r.get(1)?))) {
                Ok(v) => Some(v),
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(e) => return Err(e),
            };
            if let Some((email, role)) = target {
                let recipient = if role == "agent" { email.as_str() } else { "support@example.com" };
                insert.execute(params![ticket_id, reply_id, recipient, now])?;
            }
            done.execute(params![now, job_id])?;
        }
    }
    tx.commit()?;
    Ok(pending.len())
}

pub fn spawn_worker(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let drained = match state.writer.get().await {
                Ok(conn) => conn.interact(|c| run_job_batch(c, 64)).await.ok().and_then(|r| r.ok()).unwrap_or(0),
                Err(_) => 0,
            };
            if drained > 0 {
                continue;
            }
            tokio::select! {
                _ = state.notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(25)) => {}
            }
        }
    })
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/ping", get(ping))
        .route("/tickets", get(list_tickets))
        .route("/tickets/{id}", get(show_ticket))
        .route("/search", get(search_tickets))
        .route("/tickets/{id}/replies", post(add_reply))
        .with_state(state)
}

#[derive(Debug, Clone)]
struct Actor {
    id: i64,
    role: String,
}

fn parse_actor(headers: &HeaderMap) -> Option<Actor> {
    let raw = headers.get("x-kumi-actor")?.to_str().ok()?;
    let (id_s, role) = raw.split_once(':')?;
    if id_s.is_empty() || !id_s.bytes().all(|b| b.is_ascii_digit()) || role.is_empty() {
        return None;
    }
    let id = id_s.parse::<i64>().ok().filter(|&n| n >= 1)?;
    Some(Actor { id, role: role.to_string() })
}

fn wants_html(headers: &HeaderMap) -> bool {
    let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    accept.contains("text/html") && !accept.contains("application/json")
}

fn wants_sse(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/event-stream"))
}

fn err_resp(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(serde_json::json!({ "error": code, "message": message }))).into_response()
}

#[derive(Serialize)]
struct TicketListRow {
    id: i64,
    subject: String,
    status: String,
    reply_count: i64,
    updated_ms: i64,
    customer_name: String,
}

#[derive(Serialize)]
struct TicketDetailRow {
    id: i64,
    customer_id: i64,
    subject: String,
    body: String,
    status: String,
    reply_count: i64,
    created_ms: i64,
    updated_ms: i64,
    customer_name: String,
    customer_email: String,
}

#[derive(Serialize)]
struct ReplyRow {
    id: i64,
    author_id: i64,
    author_name: String,
    author_role: String,
    body: String,
    created_ms: i64,
}

#[derive(Template)]
#[template(path = "list.html")]
struct ListTemplate<'a> {
    title: &'a str,
    tickets: Vec<TicketListRow>,
}

#[derive(Template)]
#[template(path = "ticket.html")]
struct TicketTemplate {
    ticket: TicketDetailRow,
    replies: Vec<ReplyRow>,
}

#[derive(Serialize)]
struct TicketsOut {
    tickets: Vec<TicketListRow>,
}

#[derive(Serialize)]
struct TicketOut {
    ticket: TicketDetailRow,
    replies: Vec<ReplyRow>,
}

#[derive(Serialize)]
struct ReplyOut {
    id: i64,
    reply_id: i64,
    reply_count: i64,
}

#[derive(Serialize)]
struct PingOut {
    ok: bool,
}

async fn ping() -> Json<PingOut> {
    Json(PingOut { ok: true })
}

#[derive(Deserialize)]
struct ListQuery {
    status: Option<String>,
    limit: Option<String>,
}

async fn list_tickets(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<ListQuery>) -> Response {
    let Some(actor) = parse_actor(&headers) else {
        return err_resp(StatusCode::UNAUTHORIZED, "unauthorized", "Unauthorized");
    };
    if actor.role != "customer" && actor.role != "agent" {
        return err_resp(StatusCode::FORBIDDEN, "forbidden", "Forbidden");
    }
    let status = match q.status.as_deref() {
        None | Some("") => None,
        Some("open") => Some("open".to_string()),
        Some("closed") => Some("closed".to_string()),
        Some(_) => return err_resp(StatusCode::UNPROCESSABLE_ENTITY, "invalid", "invalid status"),
    };
    let limit = match q.limit.as_deref() {
        None | Some("") => 20i64,
        Some(raw) => match raw.parse::<i64>() {
            Ok(n) if (1..=100).contains(&n) => n,
            _ => return err_resp(StatusCode::UNPROCESSABLE_ENTITY, "invalid", "invalid limit"),
        },
    };
    let conn = match state.readers.get().await {
        Ok(c) => c,
        Err(_) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "db error"),
    };
    let is_agent = actor.role == "agent";
    let actor_id = actor.id;
    let res = conn
        .interact(move |c| {
            let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<TicketListRow> {
                Ok(TicketListRow {
                    id: r.get(0)?,
                    subject: r.get(1)?,
                    status: r.get(2)?,
                    reply_count: r.get(3)?,
                    updated_ms: r.get(4)?,
                    customer_name: r.get(5)?,
                })
            };
            match (is_agent, status) {
                (true, Some(st)) => {
                    let mut s = c.prepare_cached(
                        "SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name
                         FROM tickets JOIN users ON users.id = tickets.customer_id
                         WHERE tickets.status = ?1 ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?2",
                    )?;
                    s.query_map(params![st, limit], map_row)?.collect::<rusqlite::Result<Vec<_>>>()
                }
                (true, None) => {
                    let mut s = c.prepare_cached(
                        "SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name
                         FROM tickets JOIN users ON users.id = tickets.customer_id
                         ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?1",
                    )?;
                    s.query_map(params![limit], map_row)?.collect::<rusqlite::Result<Vec<_>>>()
                }
                (false, Some(st)) => {
                    let mut s = c.prepare_cached(
                        "SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name
                         FROM tickets JOIN users ON users.id = tickets.customer_id
                         WHERE tickets.customer_id = ?1 AND tickets.status = ?2
                         ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?3",
                    )?;
                    s.query_map(params![actor_id, st, limit], map_row)?.collect::<rusqlite::Result<Vec<_>>>()
                }
                (false, None) => {
                    let mut s = c.prepare_cached(
                        "SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name
                         FROM tickets JOIN users ON users.id = tickets.customer_id
                         WHERE tickets.customer_id = ?1
                         ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?2",
                    )?;
                    s.query_map(params![actor_id, limit], map_row)?.collect::<rusqlite::Result<Vec<_>>>()
                }
            }
        })
        .await;
    let Ok(Ok(tickets)) = res else {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "db error");
    };
    if wants_html(&headers) {
        let tmpl = ListTemplate { title: "Support Inbox", tickets };
        match tmpl.render() {
            Ok(body) => Html(body).into_response(),
            Err(_) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "render error"),
        }
    } else {
        Json(TicketsOut { tickets }).into_response()
    }
}

async fn show_ticket(State(state): State<AppState>, headers: HeaderMap, Path(id_raw): Path<String>) -> Response {
    let Some(actor) = parse_actor(&headers) else {
        return err_resp(StatusCode::UNAUTHORIZED, "unauthorized", "Unauthorized");
    };
    if actor.role != "customer" && actor.role != "agent" {
        return err_resp(StatusCode::FORBIDDEN, "forbidden", "Forbidden");
    }
    let Ok(id) = id_raw.parse::<i64>().map_err(|_| ()).and_then(|n| if n >= 1 { Ok(n) } else { Err(()) }) else {
        return err_resp(StatusCode::UNPROCESSABLE_ENTITY, "invalid", "invalid id");
    };
    let conn = match state.readers.get().await {
        Ok(c) => c,
        Err(_) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "db error"),
    };
    let sse = wants_sse(&headers);
    let res = conn
        .interact(move |c| {
            let mut st = c.prepare_cached(
                "SELECT tickets.id, tickets.customer_id, tickets.subject, tickets.body, tickets.status,
                        tickets.reply_count, tickets.created_ms, tickets.updated_ms,
                        users.name, users.email
                 FROM tickets JOIN users ON users.id = tickets.customer_id
                 WHERE tickets.id = ?1",
            )?;
            let ticket: Option<TicketDetailRow> = match st.query_row(params![id], |r| {
                Ok(TicketDetailRow {
                    id: r.get(0)?,
                    customer_id: r.get(1)?,
                    subject: r.get(2)?,
                    body: r.get(3)?,
                    status: r.get(4)?,
                    reply_count: r.get(5)?,
                    created_ms: r.get(6)?,
                    updated_ms: r.get(7)?,
                    customer_name: r.get(8)?,
                    customer_email: r.get(9)?,
                })
            }) {
                Ok(t) => Some(t),
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(e) => return Err(e),
            };
            let replies = if ticket.is_some() && !sse {
                let mut rs = c.prepare_cached(
                    "SELECT replies.id, replies.author_id, users.name, users.role, replies.body, replies.created_ms
                     FROM replies JOIN users ON users.id = replies.author_id
                     WHERE replies.ticket_id = ?1 ORDER BY replies.id ASC",
                )?;
                rs.query_map(params![id], |r| {
                    Ok(ReplyRow {
                        id: r.get(0)?,
                        author_id: r.get(1)?,
                        author_name: r.get(2)?,
                        author_role: r.get(3)?,
                        body: r.get(4)?,
                        created_ms: r.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            Ok((ticket, replies))
        })
        .await;
    let Ok(Ok((Some(ticket), replies))) = res else {
        return err_resp(StatusCode::NOT_FOUND, "not_found", "Not found");
    };
    if actor.role != "agent" && ticket.customer_id != actor.id {
        return err_resp(StatusCode::NOT_FOUND, "not_found", "Not found");
    }
    if sse {
        let rx = state.hub.subscribe(id);
        let first = tokio_stream::once(Ok::<Event, Infallible>(Event::default().event("open").data(format!("ticket-{id}"))));
        let updates = BroadcastStream::new(rx).filter_map(|msg| {
            msg.ok().map(|body| Ok::<Event, Infallible>(Event::default().event("reply").data(body)))
        });
        return Sse::new(first.chain(updates)).into_response();
    }
    if wants_html(&headers) {
        let tmpl = TicketTemplate { ticket, replies };
        match tmpl.render() {
            Ok(body) => Html(body).into_response(),
            Err(_) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "render error"),
        }
    } else {
        Json(TicketOut { ticket, replies }).into_response()
    }
}

#[derive(Deserialize)]
struct SearchQuery {
    q: Option<String>,
}

async fn search_tickets(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<SearchQuery>) -> Response {
    let Some(actor) = parse_actor(&headers) else {
        return err_resp(StatusCode::UNAUTHORIZED, "unauthorized", "Unauthorized");
    };
    if actor.role != "agent" {
        return err_resp(StatusCode::FORBIDDEN, "forbidden", "Forbidden");
    }
    let raw = query.q.as_deref().unwrap_or("").trim();
    if raw.is_empty() || raw.chars().count() > 100 {
        return err_resp(StatusCode::UNPROCESSABLE_ENTITY, "invalid", "invalid query");
    }
    let lo = raw.to_lowercase();
    let mut hi = lo.clone();
    hi.push('\u{ffff}');
    let conn = match state.readers.get().await {
        Ok(c) => c,
        Err(_) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "db error"),
    };
    let res = conn
        .interact(move |c| {
            let mut s = c.prepare_cached(
                "SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name
                 FROM tickets JOIN users ON users.id = tickets.customer_id
                 WHERE tickets.subject_lower >= ?1 AND tickets.subject_lower < ?2
                 ORDER BY tickets.subject_lower ASC, tickets.id DESC LIMIT 20",
            )?;
            s.query_map(params![lo, hi], |r| {
                Ok(TicketListRow {
                    id: r.get(0)?,
                    subject: r.get(1)?,
                    status: r.get(2)?,
                    reply_count: r.get(3)?,
                    updated_ms: r.get(4)?,
                    customer_name: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .await;
    let Ok(Ok(tickets)) = res else {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "db error");
    };
    if wants_html(&headers) {
        let tmpl = ListTemplate { title: "Search results", tickets };
        match tmpl.render() {
            Ok(body) => Html(body).into_response(),
            Err(_) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "render error"),
        }
    } else {
        Json(TicketsOut { tickets }).into_response()
    }
}

async fn add_reply(State(state): State<AppState>, headers: HeaderMap, Path(id_raw): Path<String>, body_bytes: axum::body::Bytes) -> Response {
    let Some(actor) = parse_actor(&headers) else {
        return err_resp(StatusCode::UNAUTHORIZED, "unauthorized", "Unauthorized");
    };
    if actor.role != "customer" && actor.role != "agent" {
        return err_resp(StatusCode::FORBIDDEN, "forbidden", "Forbidden");
    }
    let Ok(id) = id_raw.parse::<i64>().map_err(|_| ()).and_then(|n| if n >= 1 { Ok(n) } else { Err(()) }) else {
        return err_resp(StatusCode::UNPROCESSABLE_ENTITY, "invalid", "invalid id");
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&body_bytes) else {
        return err_resp(StatusCode::UNPROCESSABLE_ENTITY, "invalid", "invalid json");
    };
    let Some(raw_body) = val.get("body").and_then(|v| v.as_str()) else {
        return err_resp(StatusCode::UNPROCESSABLE_ENTITY, "invalid", "body required");
    };
    let body = raw_body.trim().to_string();
    let len = body.chars().count();
    if len == 0 || len > MAX_REPLY_LEN {
        return err_resp(StatusCode::UNPROCESSABLE_ENTITY, "invalid", "invalid body length");
    }
    let conn = match state.writer.get().await {
        Ok(c) => c,
        Err(_) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "db error"),
    };
    let body_for_db = body.clone();
    let is_agent = actor.role == "agent";
    let actor_id = actor.id;
    enum Outcome {
        Ok { reply_id: i64, reply_count: i64 },
        NotFound,
        Closed,
    }
    let res = conn
        .interact(move |c| -> rusqlite::Result<Outcome> {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let meta: Option<(i64, String, i64)> = {
                let mut st = tx.prepare_cached("SELECT customer_id, status, reply_count FROM tickets WHERE id = ?1")?;
                match st.query_row(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))) {
                    Ok(v) => Some(v),
                    Err(rusqlite::Error::QueryReturnedNoRows) => None,
                    Err(e) => return Err(e),
                }
            };
            let Some((customer_id, status, reply_count)) = meta else {
                return Ok(Outcome::NotFound);
            };
            if !is_agent && customer_id != actor_id {
                return Ok(Outcome::NotFound);
            }
            if status != "open" {
                return Ok(Outcome::Closed);
            }
            let now = now_ms();
            let reply_id: i64 = {
                let mut ins = tx.prepare_cached("INSERT INTO replies (ticket_id, author_id, body, created_ms) VALUES (?1, ?2, ?3, ?4) RETURNING id")?;
                ins.query_row(params![id, actor_id, body_for_db, now], |r| r.get(0))?
            };
            {
                let mut bump = tx.prepare_cached("UPDATE tickets SET reply_count = reply_count + 1, updated_ms = ?1 WHERE id = ?2")?;
                bump.execute(params![now, id])?;
            }
            {
                let mut q = tx.prepare_cached("INSERT INTO desk_jobs (ticket_id, reply_id) VALUES (?1, ?2)")?;
                q.execute(params![id, reply_id])?;
            }
            tx.commit()?;
            Ok(Outcome::Ok { reply_id, reply_count: reply_count + 1 })
        })
        .await;
    match res {
        Ok(Ok(Outcome::Ok { reply_id, reply_count })) => {
            state.hub.publish(id, body);
            state.notify.notify_one();
            Json(ReplyOut { id, reply_id, reply_count }).into_response()
        }
        Ok(Ok(Outcome::NotFound)) => err_resp(StatusCode::NOT_FOUND, "not_found", "Not found"),
        Ok(Ok(Outcome::Closed)) => err_resp(StatusCode::CONFLICT, "ticket_closed", "Ticket is closed."),
        _ => err_resp(StatusCode::INTERNAL_SERVER_ERROR, "internal", "db error"),
    }
}
