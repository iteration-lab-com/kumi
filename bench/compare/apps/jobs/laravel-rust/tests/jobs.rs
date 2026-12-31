//! The fourteen tests of ../SPEC.md. Each runs on a database of its own, in memory, built from the
//! migrations, and starts from the rows of `seeders::three_accounts`. Queued jobs and mail are
//! caught by the framework's fakes; a job is run with `app.job(..)`.
use app::http::handlers::reports;
use app::jobs::{ComputeReport, SendWelcome};
use app::mail::Welcome;
use app::seeders;
use app::sweep::sweep;
use laravel::testing::prelude::*;
use laravel::{db, mail, queue};

fn app_with_three_accounts() -> Application {
    app::testing::configure().seed(seeders::three_accounts).create()
}

const ADA: &str = "7:user";

/// A queued report of Ada's account, as a request leaves it.
async fn queued_report() -> laravel::Result<()> {
    db::query!("INSERT INTO reports (id, account_id, status, queued_ms, runs) VALUES (1, 7, 'queued', 1790000000000, 0)")
        .insert()
        .await?;

    Ok(())
}

#[laravel::test]
async fn ping_answers_without_a_caller(app: Application) {
    let response = app.get("/ping").header("accept", "application/json").await;

    response.assert_ok();
    assert_eq!(response.text(), r#"{"ok":true}"#);
}

#[laravel::test(app = app_with_three_accounts)]
async fn a_sign_up_stores_the_account_and_queues_one_welcome_job_without_running_it(app: Application) -> laravel::Result<()> {
    let (queue, mail) = (queue::fake(), mail::fake());

    let response = app.post("/signups").json(json!({ "email": "  Vera.Verify@Example.COM ", "name": "  Vera Verify  " })).await;

    let id = db::query!("SELECT MAX(id) FROM accounts").scalar::<i64>().await?.unwrap_or(0);
    response.assert_ok().assert_exact_json(json!({ "id": id }));
    app.assert_database_has("accounts", json!({ "id": id, "email": "vera.verify@example.com", "name": "Vera Verify", "welcomed": 0, "dormant": 0 }))
        .await;
    queue.assert_pushed_times::<SendWelcome>(1);
    queue.assert_pushed_where::<SendWelcome>(|job| job.account_id == id);
    mail.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = app_with_three_accounts)]
async fn a_sign_up_with_an_email_that_is_taken_is_409_and_stores_and_queues_nothing(app: Application) {
    let queue = queue::fake();

    app.post("/signups")
        .json(json!({ "email": " ADA@example.com", "name": "Another Ada" }))
        .await
        .assert_status(409)
        .assert_json_path("error", "taken");

    app.assert_database_count("accounts", 3).await;
    queue.assert_nothing_pushed();
}

#[laravel::test(app = app_with_three_accounts)]
async fn a_missing_name_an_email_without_an_at_and_a_long_name_are_rejected(app: Application) {
    let queue = queue::fake();

    for body in [
        json!({ "email": "new@example.com" }),
        json!({ "email": "new.example.com", "name": "New" }),
        json!({ "email": "new@example.com", "name": "x".repeat(101) }),
    ] {
        app.post("/signups").json(body).await.assert_unprocessable().assert_json_path("error", "invalid");
    }

    app.assert_database_count("accounts", 3).await;
    queue.assert_nothing_pushed();
}

#[laravel::test(app = app_with_three_accounts)]
async fn the_welcome_job_sends_one_mail_and_sets_welcomed(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();

    app.job(SendWelcome { account_id: 7 }).await.assert_succeeded();

    mail.assert_sent_times::<Welcome>(1);
    mail.assert_sent_where::<Welcome>(|sent| {
        sent.has_to("ada@example.com") && sent.subject() == "Welcome, Ada" && sent.text() == Some("Hello Ada, your account 7 is ready.")
    });
    // The sender and the header, on the message as the framework renders it for a transport.
    let email = mail::render(Welcome { account_id: 7, name: "Ada".into() })?;
    assert_eq!(email.from().email(), "welcome@example.com");
    assert_eq!(email.headers(), [("X-Account".to_string(), "7".to_string())]);
    app.assert_database_has("accounts", json!({ "id": 7, "welcomed": 1 })).await;

    Ok(())
}

#[laravel::test(app = app_with_three_accounts)]
async fn asking_for_a_report_stores_it_queued_and_queues_one_report_job(app: Application) -> laravel::Result<()> {
    let queue = queue::fake();

    let response = app.post("/accounts/7/reports").header("x-kumi-actor", ADA).header("accept", "application/json").await;

    let id = db::query!("SELECT MAX(id) FROM reports").scalar::<i64>().await?.unwrap_or(0);
    response.assert_ok().assert_exact_json(json!({ "id": id }));
    app.assert_database_has("reports", json!({ "id": id, "account_id": 7, "status": "queued", "runs": 0, "orders": null, "total": null, "done_ms": null }))
        .await;
    queue.assert_pushed_times::<ComputeReport>(1);
    queue.assert_pushed_where::<ComputeReport>(|job| job.report_id == id);

    Ok(())
}

#[laravel::test(app = app_with_three_accounts)]
async fn a_report_of_another_account_is_not_found_and_a_signed_out_caller_gets_401(app: Application) {
    let queue = queue::fake();

    app.post("/accounts/8/reports")
        .header("x-kumi-actor", ADA)
        .header("accept", "application/json")
        .await
        .assert_not_found()
        .assert_json_path("error", "not_found");
    app.post("/accounts/7/reports").header("accept", "application/json").await.assert_unauthorized().assert_json_path("error", "unauthorized");
    app.get("/reports/1").header("accept", "application/json").await.assert_unauthorized();

    app.assert_database_count("reports", 0).await;
    queue.assert_nothing_pushed();
}

#[laravel::test(app = app_with_three_accounts)]
async fn the_report_job_sets_the_orders_their_sum_done_and_one_run(app: Application) -> laravel::Result<()> {
    queued_report().await?;

    app.job(ComputeReport { report_id: 1 }).await.assert_succeeded();

    app.assert_database_has("reports", json!({ "id": 1, "status": "done", "orders": 3, "total": 15250, "runs": 1 })).await;
    app.assert_database_missing("reports", json!({ "id": 1, "done_ms": null })).await;

    Ok(())
}

#[laravel::test(app = app_with_three_accounts)]
async fn the_report_job_run_a_second_time_leaves_the_same_numbers_and_two_runs(app: Application) -> laravel::Result<()> {
    queued_report().await?;

    app.job(ComputeReport { report_id: 1 }).await.assert_succeeded();
    app.job(ComputeReport { report_id: 1 }).await.assert_succeeded();

    app.assert_database_has("reports", json!({ "id": 1, "status": "done", "orders": 3, "total": 15250, "runs": 2 })).await;

    Ok(())
}

#[laravel::test(app = app_with_three_accounts)]
async fn a_report_job_that_fails_after_its_update_leaves_the_report_queued(app: Application) -> laravel::Result<()> {
    queued_report().await?;
    db::query!("CREATE TRIGGER done_fails BEFORE UPDATE OF status ON reports BEGIN SELECT RAISE(ABORT, 'forced by the test'); END")
        .statement()
        .await?;

    // The attempt fails. A worker would record the job in `failed_jobs`: by default a job is tried once.
    app.job(ComputeReport { report_id: 1 }).await.assert_failed();

    app.assert_database_has("reports", json!({ "id": 1, "status": "queued", "runs": 0, "orders": null })).await;

    Ok(())
}

#[laravel::test(app = app_with_three_accounts)]
async fn a_report_is_shown_queued_with_nulls_and_done_with_its_numbers(app: Application) -> laravel::Result<()> {
    queued_report().await?;

    let queued = app.get("/reports/1").header("x-kumi-actor", ADA).header("accept", "application/json").await;
    queued.assert_ok();
    assert_eq!(queued.text(), r#"{"id":1,"status":"queued","orders":null,"total":null}"#);

    app.job(ComputeReport { report_id: 1 }).await.assert_succeeded();

    let done = app.get("/reports/1").header("x-kumi-actor", ADA).header("accept", "application/json").await;
    done.assert_ok();
    assert_eq!(done.text(), r#"{"id":1,"status":"done","orders":3,"total":15250}"#);

    app.get("/reports/1")
        .header("x-kumi-actor", "8:user")
        .header("accept", "application/json")
        .await
        .assert_not_found()
        .assert_json_path("error", "not_found");

    Ok(())
}

#[laravel::test(app = app_with_three_accounts)]
async fn the_sweep_marks_the_accounts_last_seen_before_the_cut_off_and_records_their_number(app: Application) -> laravel::Result<()> {
    sweep().await?;

    app.assert_database_has("accounts", json!({ "id": 7, "dormant": 0 })).await;
    app.assert_database_has("accounts", json!({ "id": 8, "dormant": 1 })).await;
    app.assert_database_has("accounts", json!({ "id": 9, "dormant": 1 })).await;
    app.assert_database_count("sweeps", 1).await;
    app.assert_database_has("sweeps", json!({ "marked": 2 })).await;

    Ok(())
}

#[laravel::test(app = app_with_three_accounts)]
async fn a_second_sweep_marks_none_and_records_zero(app: Application) -> laravel::Result<()> {
    sweep().await?;
    sweep().await?;

    app.assert_database_count("sweeps", 2).await;
    app.assert_database_has("sweeps", json!({ "id": 2, "marked": 0 })).await;

    Ok(())
}

#[laravel::test(app = app_with_three_accounts)]
async fn a_request_that_fails_after_it_queued_its_job_leaves_neither_the_row_nor_the_job(app: Application) {
    let queue = queue::fake();

    // What the request does in its transaction, and then a failure before the commit.
    let failed: laravel::Result<()> = db::transaction(async |tx| {
        reports::queue(tx, 7).await?;

        Err(laravel::Error::msg("forced by the test"))
    })
    .await;

    assert!(failed.is_err());
    app.assert_database_count("reports", 0).await;
    queue.assert_nothing_pushed();
}
