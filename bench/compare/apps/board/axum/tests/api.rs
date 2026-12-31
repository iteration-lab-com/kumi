//! The twelve tests of bench/compare/apps/board/SPEC.md, each on a fresh database with its own seed.
use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode, header};
use compare_axum::{app, db::Db};
use http_body_util::BodyExt;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::time::Duration;
use tempfile::TempDir;
use tower::ServiceExt;

const SCHEMA: &str = include_str!("../../schema.sql");

const TWO_BOARDS: &str = "
INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace');
INSERT INTO boards (id, name, version) VALUES (1, 'Launch', 0), (2, 'Hiring', 0);
INSERT INTO tasks (id, board_id, assignee_id, status, title) VALUES
  (1, 1, 7, 'todo', 'Write <the> plan'), (2, 1, 8, 'doing', 'Book a room'), (3, 1, 7, 'done', 'Pick a date'), (4, 2, 8, 'todo', 'Post the ad');
";

struct TestApp {
    app: Router,
    dir: TempDir,
}

/// An open event stream, as the page's EventSource holds it.
struct Events(Body);

impl Events {
    /// The next bytes of the stream, or nothing when none arrive within a moment.
    async fn next(&mut self) -> Option<String> {
        let frame = tokio::time::timeout(Duration::from_millis(200), self.0.frame()).await.ok()??.unwrap();
        Some(String::from_utf8(frame.into_data().unwrap_or_else(|_| Bytes::new()).to_vec()).unwrap())
    }
}

impl TestApp {
    fn new(seed: &str) -> TestApp {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(seed).unwrap();
        TestApp { app: app(Db::open(path.to_str().unwrap()).unwrap()), dir }
    }

    fn db(&self) -> Connection {
        Connection::open(self.dir.path().join("test.db")).unwrap()
    }

    /// One row straight from the database, to see what a request left behind: (status, title, version of the board).
    fn task(&self, id: i64) -> (String, String, i64) {
        self.db()
            .query_row("SELECT tasks.status, tasks.title, boards.version FROM tasks JOIN boards ON boards.id = tasks.board_id WHERE tasks.id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap()
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, String) {
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn get(&self, path: &str, actor: Option<i64>, accept: &str) -> (StatusCode, String) {
        let mut request = Request::get(path).header(header::ACCEPT, accept);
        if let Some(id) = actor {
            request = request.header("x-kumi-actor", format!("{id}:user"));
        }
        self.send(request.body(Body::empty()).unwrap()).await
    }

    async fn change(&self, board: i64, task: i64, actor: Option<i64>, body: Value) -> (StatusCode, Value) {
        let mut request = Request::post(format!("/boards/{board}/tasks/{task}")).header(header::CONTENT_TYPE, "application/json");
        if let Some(id) = actor {
            request = request.header("x-kumi-actor", format!("{id}:user"));
        }
        let (status, text) = self.send(request.body(Body::from(body.to_string())).unwrap()).await;
        (status, serde_json::from_str(&text).unwrap())
    }

    async fn watch(&self, board: i64) -> Events {
        let request = Request::get(format!("/boards/{board}/events")).header(header::ACCEPT, "text/event-stream").header("x-kumi-actor", "8:user");
        let response = self.app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "text/event-stream");
        Events(response.into_body())
    }
}

const JSON: &str = "application/json";

#[tokio::test]
async fn ping_answers_without_a_caller() {
    let t = TestApp::new("");
    assert_eq!(t.get("/ping", None, JSON).await, (StatusCode::OK, r#"{"ok":true}"#.to_string()));
}

#[tokio::test]
async fn the_board_as_json_has_its_version_and_its_tasks_in_order_with_the_assignee() {
    let t = TestApp::new(TWO_BOARDS);
    let (status, body) = t.get("/boards/1", Some(7), JSON).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        r#"{"board":{"id":1,"name":"Launch","version":0},"tasks":[{"id":1,"status":"todo","title":"Write <the> plan","assignee_name":"Ada"},{"id":2,"status":"doing","title":"Book a room","assignee_name":"Grace"},{"id":3,"status":"done","title":"Pick a date","assignee_name":"Ada"}]}"#
    );
}

#[tokio::test]
async fn a_signed_out_caller_gets_401_for_the_page_the_json_the_change_and_the_stream() {
    let t = TestApp::new(TWO_BOARDS);
    assert_eq!(t.get("/boards/1", None, "text/html").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(t.get("/boards/1", None, JSON).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(t.get("/boards/1/events", None, "text/event-stream").await.0, StatusCode::UNAUTHORIZED);
    let (status, body) = t.change(1, 1, None, json!({"status": "done"})).await;
    assert_eq!((status, &body["error"]), (StatusCode::UNAUTHORIZED, &json!("unauthorized")));
    assert_eq!(t.task(1), ("todo".into(), "Write <the> plan".into(), 0));
}

#[tokio::test]
async fn a_board_that_does_not_exist_is_not_found() {
    let t = TestApp::new(TWO_BOARDS);
    assert_eq!(t.get("/boards/9", Some(7), JSON).await, (StatusCode::NOT_FOUND, r#"{"error":"not_found","message":"Not found."}"#.to_string()));
    assert_eq!(t.get("/boards/9", Some(7), "text/html").await.0, StatusCode::NOT_FOUND);
    assert_eq!(t.get("/boards/9/events", Some(7), "text/event-stream").await.0, StatusCode::NOT_FOUND);
    assert_eq!(t.change(9, 1, Some(7), json!({"status": "done"})).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_page_escapes_a_title_and_has_the_three_columns() {
    let t = TestApp::new(TWO_BOARDS);
    let (status, page) = t.get("/boards/1", Some(7), "text/html").await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("<h1>Launch</h1>"));
    assert!(page.contains(r#"<li id="task-1"><span class="title">Write &#60;the&#62; plan</span> <span class="assignee">Ada</span></li>"#), "{page}");
    for column in ["todo", "doing", "done"] {
        assert!(page.contains(&format!("<h2>{column}</h2>")));
    }
    assert!(!page.contains("Post the ad"), "a task of another board is on the page");
}

#[tokio::test]
async fn changing_the_status_returns_the_task_and_version_1() {
    let t = TestApp::new(TWO_BOARDS);
    let (status, body) = t.change(1, 2, Some(7), json!({"status": "done"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.to_string(), r#"{"id":2,"status":"done","title":"Book a room","version":1}"#);
    assert_eq!(t.task(2), ("done".into(), "Book a room".into(), 1));
}

#[tokio::test]
async fn changing_the_title_stores_it_trimmed_and_leaves_the_status_alone() {
    let t = TestApp::new(TWO_BOARDS);
    let (status, body) = t.change(1, 2, Some(7), json!({"title": "  Book two rooms  "})).await;
    assert_eq!((status, &body["title"], &body["status"]), (StatusCode::OK, &json!("Book two rooms"), &json!("doing")));
    assert_eq!(t.task(2), ("doing".into(), "Book two rooms".into(), 1));
}

#[tokio::test]
async fn a_task_of_another_board_is_not_found_and_nothing_changes() {
    let t = TestApp::new(TWO_BOARDS);
    let (status, body) = t.change(1, 4, Some(7), json!({"status": "done"})).await;
    assert_eq!((status, &body["error"]), (StatusCode::NOT_FOUND, &json!("not_found")));
    assert_eq!(t.task(4), ("todo".into(), "Post the ad".into(), 0));
    assert_eq!(t.task(1).2, 0);
}

#[tokio::test]
async fn an_unknown_status_a_blank_title_and_an_empty_change_are_rejected() {
    let t = TestApp::new(TWO_BOARDS);
    for body in [json!({"status": "later"}), json!({"title": "   "}), json!({"status": "done", "title": ""}), json!({}), json!({"status": 3})] {
        let (status, answer) = t.change(1, 1, Some(7), body.clone()).await;
        assert_eq!((status, &answer["error"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!("invalid")), "{body}");
    }
    assert_eq!(t.task(1), ("todo".into(), "Write <the> plan".into(), 0));
}

#[tokio::test]
async fn a_change_is_delivered_to_a_watcher_of_that_board() {
    let t = TestApp::new(TWO_BOARDS);
    let mut events = t.watch(1).await;
    t.change(1, 2, Some(7), json!({"title": "Book two rooms"})).await;
    assert_eq!(events.next().await.as_deref(), Some("data: {\"id\":2,\"status\":\"doing\",\"title\":\"Book two rooms\",\"version\":1}\n\n"));
}

#[tokio::test]
async fn a_change_is_not_delivered_to_a_watcher_of_another_board() {
    let t = TestApp::new(TWO_BOARDS);
    let mut events = t.watch(2).await;
    assert_eq!(t.change(1, 2, Some(7), json!({"title": "Book two rooms"})).await.0, StatusCode::OK);
    assert_eq!(events.next().await, None);
}

#[tokio::test]
async fn a_failure_after_the_update_leaves_the_task_and_the_version_and_delivers_nothing() {
    let t = TestApp::new(TWO_BOARDS);
    t.db().execute_batch("CREATE TRIGGER version_fails BEFORE UPDATE ON boards BEGIN SELECT RAISE(ABORT, 'forced by the test'); END").unwrap();
    let mut events = t.watch(1).await;
    let (status, body) = t.change(1, 2, Some(7), json!({"status": "done", "title": "Changed"})).await;
    assert_eq!((status, &body["error"]), (StatusCode::INTERNAL_SERVER_ERROR, &json!("internal")));
    assert_eq!(t.task(2), ("doing".into(), "Book a room".into(), 0));
    assert_eq!(events.next().await, None);
}
