//! The twelve tests of ../SPEC.md. Each runs on a database of its own, in memory, built from the migration,
//! and starts from the rows of `seeders::two_boards`.
use app::hub::Hub;
use app::seeders;
use laravel::db;
use laravel::testing::prelude::*;
use tokio::sync::broadcast::error::TryRecvError;

fn app_with_two_boards() -> Application {
    app::testing::configure().seed(seeders::two_boards).create()
}

const ADA: &str = "7:user";

/// (status, title) of a task and the version of its board, as the database has them.
async fn task(id: i64) -> laravel::Result<(String, String, i64)> {
    let row = db::query!(
        "SELECT tasks.status, tasks.title, boards.version FROM tasks JOIN boards ON boards.id = tasks.board_id WHERE tasks.id = {id}"
    )
    .select_one()
    .await?
    .expect("the task exists");

    Ok((row.try_get("status")?, row.try_get("title")?, row.try_get("version")?))
}

#[laravel::test]
async fn ping_answers_without_a_caller(app: Application) {
    let response = app.get("/ping").header("accept", "application/json").await;

    response.assert_ok();
    assert_eq!(response.text(), r#"{"ok":true}"#);
}

#[laravel::test(app = app_with_two_boards)]
async fn the_board_as_json_has_its_version_and_its_tasks_in_order_with_the_assignee(app: Application) {
    let response = app.get("/boards/1").header("accept", "application/json").header("x-kumi-actor", ADA).await;

    response.assert_ok();
    assert_eq!(
        response.text(),
        r#"{"board":{"id":1,"name":"Launch","version":0},"tasks":[{"id":1,"status":"todo","title":"Write <the> plan","assignee_name":"Ada"},{"id":2,"status":"doing","title":"Book a room","assignee_name":"Grace"},{"id":3,"status":"done","title":"Pick a date","assignee_name":"Ada"}]}"#
    );
}

#[laravel::test(app = app_with_two_boards)]
async fn a_signed_out_caller_gets_401_for_the_page_the_json_the_change_and_the_stream(app: Application) -> laravel::Result<()> {
    app.get("/boards/1").header("accept", "text/html").await.assert_unauthorized();
    app.get("/boards/1").header("accept", "application/json").await.assert_unauthorized();
    app.get("/boards/1/events").header("accept", "text/event-stream").await.assert_unauthorized();
    app.post("/boards/1/tasks/1").json(json!({ "status": "done" })).await.assert_unauthorized().assert_json_path("error", "unauthorized");

    assert_eq!(task(1).await?, ("todo".into(), "Write <the> plan".into(), 0));

    Ok(())
}

#[laravel::test(app = app_with_two_boards)]
async fn a_board_that_does_not_exist_is_not_found(app: Application) {
    app.get("/boards/9")
        .header("accept", "application/json")
        .header("x-kumi-actor", ADA)
        .await
        .assert_not_found()
        .assert_json_path("error", "not_found");
    app.get("/boards/9").header("accept", "text/html").header("x-kumi-actor", ADA).await.assert_not_found();
    app.get("/boards/9/events").header("accept", "text/event-stream").header("x-kumi-actor", ADA).await.assert_not_found();
    app.post("/boards/9/tasks/1").header("x-kumi-actor", ADA).json(json!({ "status": "done" })).await.assert_not_found();
}

#[laravel::test(app = app_with_two_boards)]
async fn the_page_escapes_a_title_and_has_the_three_columns(app: Application) {
    let response = app.get("/boards/1").header("accept", "text/html").header("x-kumi-actor", ADA).await;

    response
        .assert_ok()
        .assert_see_html("<h1>Launch</h1>")
        .assert_see("Write <the> plan")
        .assert_dont_see_html("Write <the> plan")
        .assert_see_html(r#"<li id="task-2"><span class="title">Book a room</span> <span class="assignee">Grace</span></li>"#)
        .assert_dont_see("Post the ad");
    for column in ["todo", "doing", "done"] {
        response.assert_see_html(&format!("<h2>{column}</h2>"));
    }
}

#[laravel::test(app = app_with_two_boards)]
async fn changing_the_status_returns_the_task_and_version_1(app: Application) -> laravel::Result<()> {
    let response = app.post("/boards/1/tasks/2").header("x-kumi-actor", ADA).json(json!({ "status": "done" })).await;

    response.assert_ok();
    assert_eq!(response.text(), r#"{"id":2,"status":"done","title":"Book a room","version":1}"#);
    assert_eq!(task(2).await?, ("done".into(), "Book a room".into(), 1));

    Ok(())
}

#[laravel::test(app = app_with_two_boards)]
async fn changing_the_title_stores_it_trimmed_and_leaves_the_status_alone(app: Application) -> laravel::Result<()> {
    app.post("/boards/1/tasks/2")
        .header("x-kumi-actor", ADA)
        .json(json!({ "title": "  Book two rooms  " }))
        .await
        .assert_ok()
        .assert_json_path("title", "Book two rooms")
        .assert_json_path("status", "doing");

    assert_eq!(task(2).await?, ("doing".into(), "Book two rooms".into(), 1));

    Ok(())
}

#[laravel::test(app = app_with_two_boards)]
async fn a_task_of_another_board_is_not_found_and_nothing_changes(app: Application) -> laravel::Result<()> {
    app.post("/boards/1/tasks/4")
        .header("x-kumi-actor", ADA)
        .json(json!({ "status": "done" }))
        .await
        .assert_not_found()
        .assert_json_path("error", "not_found");

    assert_eq!(task(4).await?, ("todo".into(), "Post the ad".into(), 0));
    assert_eq!(task(1).await?.2, 0);

    Ok(())
}

#[laravel::test(app = app_with_two_boards)]
async fn an_unknown_status_a_blank_title_and_an_empty_change_are_rejected(app: Application) -> laravel::Result<()> {
    for body in [
        json!({ "status": "later" }),
        json!({ "title": "   " }),
        json!({ "status": "done", "title": "" }),
        json!({}),
        json!({ "status": 3 }),
    ] {
        app.post("/boards/1/tasks/1")
            .header("x-kumi-actor", ADA)
            .json(body)
            .await
            .assert_unprocessable()
            .assert_json_path("error", "invalid");
    }

    assert_eq!(task(1).await?, ("todo".into(), "Write <the> plan".into(), 0));

    Ok(())
}

#[laravel::test(app = app_with_two_boards)]
async fn a_change_is_delivered_to_a_watcher_of_that_board(app: Application) -> laravel::Result<()> {
    // What an open event stream holds: a subscription to the board in the application's hub.
    let mut watcher = laravel::resolve::<Hub>().await?.subscribe(1);

    app.post("/boards/1/tasks/2").header("x-kumi-actor", ADA).json(json!({ "title": "Book two rooms" })).await.assert_ok();

    assert_eq!(&*watcher.try_recv().expect("the change was delivered"), r#"{"id":2,"status":"doing","title":"Book two rooms","version":1}"#);

    Ok(())
}

#[laravel::test(app = app_with_two_boards)]
async fn a_change_is_not_delivered_to_a_watcher_of_another_board(app: Application) -> laravel::Result<()> {
    let mut watcher = laravel::resolve::<Hub>().await?.subscribe(2);

    app.post("/boards/1/tasks/2").header("x-kumi-actor", ADA).json(json!({ "title": "Book two rooms" })).await.assert_ok();

    assert_eq!(watcher.try_recv().unwrap_err(), TryRecvError::Empty);

    Ok(())
}

#[laravel::test(app = app_with_two_boards)]
async fn a_failure_after_the_update_leaves_the_task_and_the_version_and_delivers_nothing(app: Application) -> laravel::Result<()> {
    db::query!("CREATE TRIGGER version_fails BEFORE UPDATE ON boards BEGIN SELECT RAISE(ABORT, 'forced by the test'); END")
        .statement()
        .await?;
    let mut watcher = laravel::resolve::<Hub>().await?.subscribe(1);

    app.post("/boards/1/tasks/2")
        .header("x-kumi-actor", ADA)
        .json(json!({ "status": "done", "title": "Changed" }))
        .await
        .assert_internal_server_error()
        .assert_json_path("error", "internal");

    assert_eq!(task(2).await?, ("doing".into(), "Book a room".into(), 0));
    assert_eq!(watcher.try_recv().unwrap_err(), TryRecvError::Empty);

    Ok(())
}
