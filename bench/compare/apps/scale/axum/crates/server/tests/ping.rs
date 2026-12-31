use common::db::Db;
use testkit::{StatusCode, TestApp, json};

/// The whole app, on the state the test helper adds.
fn routes() -> axum::Router<Db> {
    server::routes()
}

#[tokio::test]
async fn ping_answers_without_a_caller() {
    let (status, body) = TestApp::new(routes(), "").get("/ping").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, r#"{"ok":true}"#);
}

#[tokio::test]
async fn a_signed_out_caller_gets_401() {
    let (status, body) = TestApp::new(routes(), "").post("/g00/s000/1", None, json!({"amount": 50, "note": "a"})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains(r#""error":"unauthorized""#), "{body}");
}
