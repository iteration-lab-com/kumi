//! What the tests of every crate share: the routes under test on a fresh database with the test's own rows.
use axum::Router;
use axum::body::Body;
use axum::http::{Request, header};
use common::db::Db;
use http_body_util::BodyExt;
use rusqlite::Connection;
use tempfile::TempDir;
use tower::ServiceExt;

pub use axum::http::StatusCode;
pub use serde_json::{Value, json};

const SCHEMA: &str = include_str!("../../../schema.sql");

pub struct TestApp {
    app: Router,
    dir: TempDir,
}

impl TestApp {
    /// `routes` on a new database file that holds the schema and `seed`.
    pub fn new(routes: Router<Db>, seed: &str) -> TestApp {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(seed).unwrap();
        TestApp { app: routes.with_state(Db::open(path.to_str().unwrap()).unwrap()), dir }
    }

    /// One value straight from the database, to see what a request left behind.
    pub fn value(&self, sql: &str) -> i64 {
        Connection::open(self.dir.path().join("test.db")).unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, String) {
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    pub async fn get(&self, path: &str) -> (StatusCode, String) {
        self.send(Request::get(path).header(header::ACCEPT, "application/json").body(Body::empty()).unwrap()).await
    }

    /// A POST with a JSON body, as user `actor` (`None`: signed out). The answer's status and its body as text.
    pub async fn post(&self, path: &str, actor: Option<i64>, body: Value) -> (StatusCode, String) {
        let mut request = Request::post(path).header(header::CONTENT_TYPE, "application/json");
        if let Some(id) = actor {
            request = request.header("x-kumi-actor", format!("{id}:user"));
        }
        self.send(request.body(Body::from(body.to_string())).unwrap()).await
    }
}
