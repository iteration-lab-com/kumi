//! The two tests of the whole app. Every domain's are in the file named after it.
use laravel::testing::prelude::*;

#[laravel::test]
async fn ping_answers_without_a_caller(app: Application) {
    let response = app.get("/ping").header("accept", "application/json").await;

    response.assert_ok();
    assert_eq!(response.text(), r#"{"ok":true}"#);
}

#[laravel::test]
async fn a_signed_out_caller_gets_401(app: Application) {
    app.post("/g00/s000/1")
        .json(json!({ "amount": 50, "note": "a" }))
        .await
        .assert_unauthorized()
        .assert_json_path("error", "unauthorized");
}
