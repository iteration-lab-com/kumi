//! The fourteen tests of bench/compare/apps/jobs/SPEC.md, each on a fresh database with its own rows.
//! Requests go through the router in-process; jobs are run by calling the function their worker calls.
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use compare_axum::db::{Db, now_ms};
use compare_axum::{app, jobs};
use http_body_util::BodyExt;
use lettre::transport::stub::AsyncStubTransport;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const SCHEMA: &str = include_str!("../../schema.sql");

const ROWS: &str = "
INSERT INTO accounts (id, email, name, created_ms, last_seen_ms, welcomed, dormant) VALUES
  (7, 'ada@example.com', 'Ada', 1790000000000, 1790000001000, 0, 0),
  (8, 'grace@example.com', 'Grace', 1790000000000, 1790000002000, 1, 0);
INSERT INTO orders (account_id, amount) VALUES (7, 500), (7, 1250), (7, 13500), (8, 999);
INSERT INTO reports (id, account_id, status, queued_ms, done_ms, orders, total, runs) VALUES
  (1, 7, 'queued', 1790000000000, NULL, NULL, NULL, 0),
  (2, 7, 'done', 1790000000000, 1790000000250, 20, 15250, 1),
  (3, 8, 'queued', 1790000000000, NULL, NULL, NULL, 0);
";

struct TestApp {
    app: Router,
    db: Db,
    _dir: TempDir,
}

impl TestApp {
    async fn new(rows: &'static str) -> TestApp {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.db");
        std::fs::File::create(&path).unwrap();
        let db = Db::open(path.to_str().unwrap()).await.unwrap();
        sqlx::raw_sql(SCHEMA).execute(&db.pool).await.unwrap();
        sqlx::raw_sql(rows).execute(&db.pool).await.unwrap();
        jobs::migrate(&db).await.unwrap();
        TestApp { app: app(db.clone()), db, _dir: dir }
    }

    /// One value straight from the database, to see what a request or a job left behind.
    async fn value(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.db.pool).await.unwrap()
    }

    async fn text(&self, sql: &'static str) -> String {
        sqlx::query_scalar(sql).fetch_one(&self.db.pool).await.unwrap()
    }

    /// How many jobs wait in the queue of this kind of job.
    async fn queued<T>(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM Jobs WHERE job_type = ? AND status = 'Pending'")
            .bind(std::any::type_name::<T>())
            .fetch_one(&self.db.pool)
            .await
            .unwrap()
    }

    async fn send(&self, mut request: axum::http::request::Builder, actor: Option<i64>, body: Option<Value>) -> (StatusCode, String) {
        request = request.header(header::ACCEPT, "application/json");
        if let Some(id) = actor {
            request = request.header("x-kumi-actor", format!("{id}:user"));
        }
        let request = match body {
            Some(body) => request.header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())),
            None => request.body(Body::empty()),
        };
        let response = self.app.clone().oneshot(request.unwrap()).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn sign_up(&self, body: Value) -> (StatusCode, Value) {
        let (status, text) = self.send(Request::post("/signups"), None, Some(body)).await;
        (status, serde_json::from_str(&text).unwrap())
    }

    async fn ask_for_report(&self, account: i64, actor: Option<i64>) -> (StatusCode, Value) {
        let (status, text) = self.send(Request::post(format!("/accounts/{account}/reports")), actor, None).await;
        (status, serde_json::from_str(&text).unwrap())
    }
}

#[tokio::test]
async fn ping_answers_without_a_caller() {
    let t = TestApp::new("").await;
    assert_eq!(t.send(Request::get("/ping"), None, None).await, (StatusCode::OK, r#"{"ok":true}"#.to_string()));
}

#[tokio::test]
async fn a_sign_up_stores_the_account_and_queues_one_welcome_job_without_running_it() {
    let t = TestApp::new(ROWS).await;
    let before = now_ms();
    let (status, body) = t.sign_up(json!({"email": "  Lin@Example.COM ", "name": "  Lin Clark  "})).await;
    assert_eq!((status, &body), (StatusCode::OK, &json!({"id": 9})));
    assert_eq!(t.text("SELECT email || '|' || name FROM accounts WHERE id = 9").await, "lin@example.com|Lin Clark");
    assert_eq!(t.value("SELECT COUNT(*) FROM accounts WHERE id = 9 AND welcomed = 0 AND dormant = 0 AND created_ms = last_seen_ms").await, 1);
    assert!((before..=now_ms()).contains(&t.value("SELECT created_ms FROM accounts WHERE id = 9").await));
    assert_eq!(t.queued::<jobs::WelcomeJob>().await, 1);
    assert_eq!(t.text("SELECT CAST(job AS TEXT) FROM Jobs").await, r#"{"account_id":9}"#);
}

#[tokio::test]
async fn a_sign_up_with_an_email_that_is_taken_is_409_and_stores_and_queues_nothing() {
    let t = TestApp::new(ROWS).await;
    let (status, body) = t.sign_up(json!({"email": " ADA@example.com", "name": "Another Ada"})).await;
    assert_eq!((status, body["error"].as_str()), (StatusCode::CONFLICT, Some("taken")));
    assert_eq!(t.value("SELECT COUNT(*) FROM accounts").await, 2);
    assert_eq!(t.queued::<jobs::WelcomeJob>().await, 0);
}

#[tokio::test]
async fn a_missing_name_an_email_without_at_and_a_long_name_are_each_rejected() {
    let t = TestApp::new(ROWS).await;
    for body in
        [json!({"email": "lin@example.com"}), json!({"email": "lin.example.com", "name": "Lin"}), json!({"email": "lin@example.com", "name": "x".repeat(101)})]
    {
        let (status, answer) = t.sign_up(body.clone()).await;
        assert_eq!((status, answer["error"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid")), "{body}");
    }
    assert_eq!(t.value("SELECT COUNT(*) FROM accounts").await, 2);
    assert_eq!(t.queued::<jobs::WelcomeJob>().await, 0);
}

#[tokio::test]
async fn the_welcome_job_sends_one_mail_as_specified_and_sets_welcomed() {
    let t = TestApp::new(ROWS).await;
    let mailer = AsyncStubTransport::new_ok();
    jobs::send_welcome(&t.db, &mailer, 7).await.unwrap();
    let sent = mailer.messages().await;
    assert_eq!(sent.len(), 1);
    let (envelope, message) = &sent[0];
    assert_eq!(envelope.from().map(|a| a.to_string()), Some("welcome@example.com".to_string()));
    assert_eq!(envelope.to().iter().map(|a| a.to_string()).collect::<Vec<_>>(), ["ada@example.com"]);
    let (head, text) = message.split_once("\r\n\r\n").unwrap();
    for line in ["From: welcome@example.com", "To: ada@example.com", "Subject: Welcome, Ada", "X-Account: 7"] {
        assert!(head.split("\r\n").any(|l| l == line), "no line {line:?} in\n{head}");
    }
    assert_eq!(text.trim_end(), "Hello Ada, your account 7 is ready.");
    assert_eq!(t.value("SELECT welcomed FROM accounts WHERE id = 7").await, 1);
}

#[tokio::test]
async fn asking_for_a_report_stores_it_queued_and_queues_one_report_job() {
    let t = TestApp::new(ROWS).await;
    let before = now_ms();
    let (status, body) = t.ask_for_report(7, Some(7)).await;
    assert_eq!((status, &body), (StatusCode::OK, &json!({"id": 4})));
    assert_eq!(t.value("SELECT COUNT(*) FROM reports WHERE id = 4 AND account_id = 7 AND status = 'queued' AND runs = 0 AND done_ms IS NULL AND orders IS NULL AND total IS NULL").await, 1);
    assert!((before..=now_ms()).contains(&t.value("SELECT queued_ms FROM reports WHERE id = 4").await));
    assert_eq!(t.queued::<jobs::ReportJob>().await, 1);
    assert_eq!(t.text("SELECT CAST(job AS TEXT) FROM Jobs").await, r#"{"report_id":4}"#);
}

#[tokio::test]
async fn a_report_of_another_account_is_not_found_and_a_signed_out_caller_gets_401() {
    let t = TestApp::new(ROWS).await;
    let (status, body) = t.ask_for_report(8, Some(7)).await;
    assert_eq!((status, body["error"].as_str()), (StatusCode::NOT_FOUND, Some("not_found")));
    let (status, body) = t.ask_for_report(7, None).await;
    assert_eq!((status, body["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("unauthorized")));
    assert_eq!(t.value("SELECT COUNT(*) FROM reports").await, 3);
    assert_eq!(t.queued::<jobs::ReportJob>().await, 0);
}

#[tokio::test]
async fn the_report_job_sets_the_numbers_done_and_runs() {
    let t = TestApp::new(ROWS).await;
    let before = now_ms();
    jobs::compute_report(&t.db, 1).await.unwrap();
    assert_eq!(t.text("SELECT orders || '|' || total || '|' || status || '|' || runs FROM reports WHERE id = 1").await, "3|15250|done|1");
    assert!((before..=now_ms()).contains(&t.value("SELECT done_ms FROM reports WHERE id = 1").await));
}

#[tokio::test]
async fn the_report_job_run_a_second_time_leaves_the_same_numbers_and_runs_2() {
    let t = TestApp::new(ROWS).await;
    jobs::compute_report(&t.db, 1).await.unwrap();
    jobs::compute_report(&t.db, 1).await.unwrap();
    assert_eq!(t.text("SELECT orders || '|' || total || '|' || status || '|' || runs FROM reports WHERE id = 1").await, "3|15250|done|2");
}

#[tokio::test]
async fn a_report_job_that_fails_after_its_update_leaves_the_report_queued() {
    let t = TestApp::new(ROWS).await;
    sqlx::raw_sql("CREATE TRIGGER report_fails AFTER UPDATE ON reports BEGIN SELECT RAISE(ABORT, 'forced by the test'); END")
        .execute(&t.db.pool)
        .await
        .unwrap();
    // The worker gets this error, marks the job as failed and takes it again later: apalis-sqlite fetches failed jobs until their attempts are used up (25 by default).
    let error = jobs::compute_report(&t.db, 1).await.unwrap_err();
    assert!(error.to_string().contains("forced by the test"), "{error}");
    assert_eq!(
        t.value("SELECT COUNT(*) FROM reports WHERE id = 1 AND status = 'queued' AND runs = 0 AND done_ms IS NULL AND orders IS NULL AND total IS NULL").await,
        1
    );
}

#[tokio::test]
async fn a_report_shows_as_queued_and_as_done_and_another_accounts_is_not_found() {
    let t = TestApp::new(ROWS).await;
    assert_eq!(
        t.send(Request::get("/reports/1"), Some(7), None).await,
        (StatusCode::OK, r#"{"id":1,"status":"queued","orders":null,"total":null}"#.to_string())
    );
    assert_eq!(t.send(Request::get("/reports/2"), Some(7), None).await, (StatusCode::OK, r#"{"id":2,"status":"done","orders":20,"total":15250}"#.to_string()));
    assert_eq!(t.send(Request::get("/reports/3"), Some(7), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(t.send(Request::get("/reports/1"), None, None).await.0, StatusCode::UNAUTHORIZED);
}

const SWEPT: &str = "
INSERT INTO accounts (id, email, name, created_ms, last_seen_ms, welcomed, dormant) VALUES
  (1, 'gone@example.com', 'Gone', 0, 1787407999999, 1, 0),
  (2, 'edge@example.com', 'Edge', 0, 1787408000000, 1, 0),
  (3, 'here@example.com', 'Here', 0, 1790000000000, 1, 0),
  (4, 'long@example.com', 'Long gone', 0, 5, 1, 0);
";

#[tokio::test]
async fn the_sweep_marks_the_accounts_last_seen_before_the_cut_off_and_records_their_number() {
    let t = TestApp::new(SWEPT).await;
    let before = now_ms();
    assert_eq!(jobs::sweep(&t.db).await.unwrap(), 2);
    assert_eq!(t.text("SELECT group_concat(id) FROM (SELECT id FROM accounts WHERE dormant = 1 ORDER BY id)").await, "1,4");
    assert_eq!(t.value("SELECT COUNT(*) FROM sweeps WHERE marked = 2").await, 1);
    assert!((before..=now_ms()).contains(&t.value("SELECT ran_ms FROM sweeps").await));
}

#[tokio::test]
async fn a_second_sweep_marks_none_and_records_a_row_with_0() {
    let t = TestApp::new(SWEPT).await;
    jobs::sweep(&t.db).await.unwrap();
    assert_eq!(jobs::sweep(&t.db).await.unwrap(), 0);
    assert_eq!(t.text("SELECT group_concat(marked) FROM (SELECT marked FROM sweeps ORDER BY id)").await, "2,0");
    assert_eq!(t.value("SELECT COUNT(*) FROM accounts WHERE dormant = 1").await, 2);
}

#[tokio::test]
async fn a_request_that_fails_after_it_queued_its_job_leaves_neither_the_row_nor_the_job() {
    let t = TestApp::new(ROWS).await;
    // The job is the last thing a request writes: its insert is made to fail after the row's.
    sqlx::raw_sql("CREATE TRIGGER queue_fails AFTER INSERT ON Jobs BEGIN SELECT RAISE(ABORT, 'forced by the test'); END").execute(&t.db.pool).await.unwrap();
    assert_eq!(t.sign_up(json!({"email": "lin@example.com", "name": "Lin"})).await.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(t.ask_for_report(7, Some(7)).await.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(t.value("SELECT COUNT(*) FROM accounts").await, 2);
    assert_eq!(t.value("SELECT COUNT(*) FROM reports").await, 3);
    assert_eq!(t.value("SELECT COUNT(*) FROM Jobs").await, 0);
}
