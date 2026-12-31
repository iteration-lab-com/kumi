//! The eleven tests of bench/compare/apps/invoices/SPEC.md, each on a fresh database with its own seed.
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use compare_axum::{app, db::Db};
use http_body_util::BodyExt;
use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const SCHEMA: &str = include_str!("../../schema.sql");

const TWO_USERS: &str = "
INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace');
INSERT INTO customers (id, owner_id, name, email) VALUES (1, 7, 'Northwind <Ltd>', 'n@example.com'), (2, 8, 'Contoso', 'c@example.com');
INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES
  (1, 7, 1, 'sent', 153450, 1790000001000), (2, 8, 2, 'draft', 500, 1790000002000), (3, 7, 1, 'draft', 0, 1790000003000);
INSERT INTO lines (id, invoice_id, description, quantity, unit_price) VALUES
  (5, 1, 'Design', 2, 15000), (6, 1, 'Build', 1, 123450), (7, 2, 'Hosting', 1, 500);
";

struct TestApp {
    app: Router,
    dir: TempDir,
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

    /// One value straight from the database, to see what a request left behind.
    fn value(&self, sql: &str) -> i64 {
        Connection::open(self.dir.path().join("test.db")).unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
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

    async fn add_line(&self, invoice: i64, actor: i64, body: Value) -> (StatusCode, Value) {
        let request = Request::post(format!("/invoices/{invoice}/lines"))
            .header("x-kumi-actor", format!("{actor}:user"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let (status, text) = self.send(request).await;
        (status, serde_json::from_str(&text).unwrap())
    }
}

const JSON: &str = "application/json";

#[tokio::test]
async fn ping_answers_without_a_caller() {
    let t = TestApp::new("");
    assert_eq!(t.get("/ping", None, JSON).await, (StatusCode::OK, r#"{"ok":true}"#.to_string()));
}

#[tokio::test]
async fn invoice_json_has_the_invoice_the_customer_and_the_lines_with_amounts() {
    let t = TestApp::new(TWO_USERS);
    let (status, body) = t.get("/invoices/1", Some(7), JSON).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        r#"{"invoice":{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>","customer_email":"n@example.com"},"lines":[{"id":5,"description":"Design","quantity":2,"unit_price":15000,"amount":30000},{"id":6,"description":"Build","quantity":1,"unit_price":123450,"amount":123450}]}"#
    );
}

#[tokio::test]
async fn another_users_invoice_is_not_found() {
    let t = TestApp::new(TWO_USERS);
    let (status, body) = t.get("/invoices/2", Some(7), JSON).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["error"], "not_found");
}

#[tokio::test]
async fn a_signed_out_caller_gets_401() {
    let t = TestApp::new(TWO_USERS);
    assert_eq!(t.get("/invoices/1", None, JSON).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(t.get("/invoices/1", None, "text/html").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(t.get("/invoices", None, JSON).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_invoice_page_escapes_the_customer_name_and_shows_the_total_as_money() {
    let t = TestApp::new(TWO_USERS);
    let (status, body) = t.get("/invoices/1", Some(7), "text/html").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Northwind &#60;Ltd&#62;"), "{body}");
    assert!(body.contains(r#"<th class="num">1,534.50</th>"#), "{body}");
    assert!(body.contains(r#"<td>Build</td><td class="num">1</td><td class="num">1,234.50</td><td class="num">1,234.50</td>"#), "{body}");
}

#[tokio::test]
async fn the_list_returns_only_the_callers_invoices_newest_first() {
    let t = TestApp::new(TWO_USERS);
    let (status, body) = t.get("/invoices", Some(7), JSON).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        r#"{"invoices":[{"id":3,"status":"draft","total":0,"created_ms":1790000003000,"customer_name":"Northwind <Ltd>"},{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>"}]}"#
    );
}

#[tokio::test]
async fn the_list_respects_limit_and_rejects_limits_out_of_range() {
    let t = TestApp::new(TWO_USERS);
    let (status, body) = t.get("/invoices?limit=1", Some(7), JSON).await;
    assert_eq!(status, StatusCode::OK);
    let list: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(list["invoices"].as_array().unwrap().len(), 1);
    assert_eq!(list["invoices"][0]["id"], 3);
    assert_eq!(t.get("/invoices?limit=0", Some(7), JSON).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(t.get("/invoices?limit=1000", Some(7), JSON).await.0, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn adding_a_line_returns_the_new_line_id_and_updates_the_stored_total() {
    let t = TestApp::new(TWO_USERS);
    let (status, body) = t.add_line(1, 7, json!({"description": "  Test  ", "quantity": 3, "unit_price": 12050})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"id": 1, "line_id": 8, "total": 189600}));
    assert_eq!(t.value("SELECT total FROM invoices WHERE id = 1"), 189600);
    assert_eq!(t.value("SELECT COUNT(*) FROM lines WHERE id = 8 AND description = 'Test'"), 1);
}

#[tokio::test]
async fn adding_a_line_to_another_users_invoice_is_not_found_and_changes_nothing() {
    let t = TestApp::new(TWO_USERS);
    let (status, body) = t.add_line(2, 7, json!({"description": "Test", "quantity": 1, "unit_price": 100})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "not_found");
    assert_eq!(t.value("SELECT COUNT(*) FROM lines"), 3);
    assert_eq!(t.value("SELECT total FROM invoices WHERE id = 2"), 500);
}

#[tokio::test]
async fn a_blank_description_a_zero_quantity_and_a_negative_price_are_rejected() {
    let t = TestApp::new(TWO_USERS);
    for body in [
        json!({"description": "   ", "quantity": 1, "unit_price": 100}),
        json!({"description": "Test", "quantity": 0, "unit_price": 100}),
        json!({"description": "Test", "quantity": 1, "unit_price": -1}),
    ] {
        let (status, answer) = t.add_line(1, 7, body.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(answer["error"], "invalid");
    }
    assert_eq!(t.value("SELECT COUNT(*) FROM lines"), 3);
}

#[tokio::test]
async fn a_failure_after_the_insert_leaves_no_line_and_the_old_total() {
    let t = TestApp::new(&format!(
        "{TWO_USERS} CREATE TRIGGER total_fails BEFORE UPDATE ON invoices BEGIN SELECT RAISE(ABORT, 'forced by the test'); END;"
    ));
    let (status, _) = t.add_line(1, 7, json!({"description": "Test", "quantity": 1, "unit_price": 100})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(t.value("SELECT COUNT(*) FROM lines"), 3);
    assert_eq!(t.value("SELECT total FROM invoices WHERE id = 1"), 153450);
}
