use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use compare_axum::desk;
use http_body_util::BodyExt;
use tempfile::NamedTempFile;
use tower::ServiceExt;

async fn setup() -> (NamedTempFile, desk::AppState, axum::Router) {
    let f = NamedTempFile::new().unwrap();
    let path = f.path().to_str().unwrap().to_string();
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(include_str!("../../schema.sql")).unwrap();
        c.execute_batch(
            "INSERT INTO users (id, name, email, role) VALUES
               (1, 'Ada Customer', 'customer1@example.com', 'customer'),
               (2, 'Ben Customer', 'customer2@example.com', 'customer'),
               (451, 'Cara Agent', 'agent1@example.com', 'agent');
             INSERT INTO tickets (id, customer_id, subject, subject_lower, body, status, reply_count, created_ms, updated_ms) VALUES
               (1, 1, 'Billing <question>', 'billing <question>', 'Need help.', 'open', 1, 1790000001000, 1790000002000),
               (2, 2, 'Login trouble', 'login trouble', 'Cannot sign in.', 'open', 1, 1790000003000, 1790000004000),
               (3, 1, 'Closed issue', 'closed issue', 'Resolved.', 'closed', 1, 1790000005000, 1790000006000);
             INSERT INTO replies (id, ticket_id, author_id, body, created_ms) VALUES
               (1, 1, 1, 'Initial.', 1790000002000),
               (2, 2, 2, 'Help.', 1790000004000),
               (3, 3, 451, 'Done.', 1790000006000);",
        )
        .unwrap();
    }
    let state = desk::AppState::open(&path).await.unwrap();
    let app = desk::router(state.clone());
    (f, state, app)
}

#[tokio::test]
async fn ping_and_roles() {
    let (_f, _state, app) = setup().await;
    let res = app.clone().oneshot(Request::get("/ping").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let res = app.clone().oneshot(Request::get("/tickets").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app
        .clone()
        .oneshot(Request::get("/tickets").header("x-kumi-actor", "1:guest").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let res = app
        .clone()
        .oneshot(Request::get("/tickets/1").header("x-kumi-actor", "2:customer").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    let res = app
        .oneshot(Request::get("/search?q=billing").header("x-kumi-actor", "1:customer").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn html_escapes_and_reply_queues_notification() {
    let (_f, state, app) = setup().await;
    let res = app
        .clone()
        .oneshot(
            Request::get("/tickets/1")
                .header("x-kumi-actor", "451:agent")
                .header("accept", "text/html")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(html.contains("&lt;question&gt;") || html.contains("&#60;question&#62;"));
    assert!(!html.contains("<question>"));

    let mut rx = state.hub.subscribe(1);
    let res = app
        .clone()
        .oneshot(
            Request::post("/tickets/1/replies")
                .header("x-kumi-actor", "451:agent")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"body":"  On it!  "}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(v["reply_count"], 2);
    assert_eq!(rx.try_recv().unwrap(), "On it!");

    let conn = state.writer.get().await.unwrap();
    let done = conn.interact(|c| desk::run_job_batch(c, 64)).await.unwrap().unwrap();
    drop(conn);
    assert_eq!(done, 1);

    let res = app
        .oneshot(
            Request::post("/tickets/3/replies")
                .header("x-kumi-actor", "451:agent")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"body":"Too late"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CONFLICT);
}
