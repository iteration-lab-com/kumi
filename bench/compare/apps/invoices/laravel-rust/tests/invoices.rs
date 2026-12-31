//! The eleven tests of ../SPEC.md. Each runs on a database of its own, in memory, built from the migration,
//! and starts from the rows of `seeders::two_users`.
use app::seeders;
use laravel::db;
use laravel::testing::prelude::*;

fn app_with_two_users() -> Application {
    app::testing::configure().seed(seeders::two_users).create()
}

const ADA: &str = "7:user";

#[laravel::test]
async fn ping_answers_without_a_caller(app: Application) {
    let response = app.get("/ping").header("accept", "application/json").await;

    response.assert_ok();
    assert_eq!(response.text(), r#"{"ok":true}"#);
}

#[laravel::test(app = app_with_two_users)]
async fn the_invoice_as_json_has_the_invoice_the_customer_and_the_lines_with_amounts(app: Application) {
    let response = app.get("/invoices/1").header("accept", "application/json").header("x-kumi-actor", ADA).await;

    response.assert_ok();
    assert_eq!(
        response.text(),
        r#"{"invoice":{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>","customer_email":"n@example.com"},"lines":[{"id":5,"description":"Design","quantity":2,"unit_price":15000,"amount":30000},{"id":6,"description":"Build","quantity":1,"unit_price":123450,"amount":123450}]}"#
    );
}

#[laravel::test(app = app_with_two_users)]
async fn another_users_invoice_is_not_found(app: Application) {
    app.get("/invoices/2")
        .header("accept", "application/json")
        .header("x-kumi-actor", ADA)
        .await
        .assert_not_found()
        .assert_json_path("error", "not_found");
}

#[laravel::test(app = app_with_two_users)]
async fn a_signed_out_caller_gets_401(app: Application) {
    app.get("/invoices/1").header("accept", "application/json").await.assert_unauthorized().assert_json_path("error", "unauthorized");
    app.get("/invoices/1").header("accept", "text/html").await.assert_unauthorized();
    app.get("/invoices").header("accept", "application/json").await.assert_unauthorized();
}

#[laravel::test(app = app_with_two_users)]
async fn the_invoice_page_escapes_the_customer_name_and_shows_the_total_as_money(app: Application) {
    app.get("/invoices/1")
        .header("accept", "text/html")
        .header("x-kumi-actor", ADA)
        .await
        .assert_ok()
        .assert_dont_see_html("Northwind <Ltd>")
        .assert_see("Northwind <Ltd>")
        .assert_see_html(r#"<th class="num">1,534.50</th>"#)
        .assert_see_html(r#"<td>Build</td><td class="num">1</td><td class="num">1,234.50</td><td class="num">1,234.50</td>"#);
}

#[laravel::test(app = app_with_two_users)]
async fn the_list_returns_only_the_callers_invoices_newest_first(app: Application) {
    let response = app.get("/invoices").header("accept", "application/json").header("x-kumi-actor", ADA).await;

    response.assert_ok();
    assert_eq!(
        response.text(),
        r#"{"invoices":[{"id":3,"status":"draft","total":0,"created_ms":1790000003000,"customer_name":"Northwind <Ltd>"},{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>"}]}"#
    );
}

#[laravel::test(app = app_with_two_users)]
async fn the_list_respects_limit_and_rejects_limits_out_of_range(app: Application) {
    app.get("/invoices?limit=1")
        .header("accept", "application/json")
        .header("x-kumi-actor", ADA)
        .await
        .assert_ok()
        .assert_json_count_at("invoices", 1)
        .assert_json_path("invoices.0.id", 3);

    for limit in ["0", "1000"] {
        app.get(format!("/invoices?limit={limit}"))
            .header("accept", "application/json")
            .header("x-kumi-actor", ADA)
            .await
            .assert_unprocessable();
    }
}

#[laravel::test(app = app_with_two_users)]
async fn adding_a_line_returns_the_new_line_id_and_updates_the_stored_total(app: Application) -> laravel::Result<()> {
    let response = app
        .post("/invoices/1/lines")
        .header("x-kumi-actor", ADA)
        .json(json!({ "description": "  Test  ", "quantity": 3, "unit_price": 12050 }))
        .await;

    let line_id = db::query!("SELECT MAX(id) FROM lines").scalar::<i64>().await?.unwrap_or(0);
    response.assert_ok().assert_exact_json(json!({ "id": 1, "line_id": line_id, "total": 189600 }));
    app.assert_database_has("invoices", json!({ "id": 1, "total": 189600 })).await;
    app.assert_database_has("lines", json!({ "id": line_id, "invoice_id": 1, "description": "Test", "quantity": 3 })).await;
    app.assert_database_count("lines", 4).await;

    Ok(())
}

#[laravel::test(app = app_with_two_users)]
async fn adding_a_line_to_another_users_invoice_is_not_found_and_changes_nothing(app: Application) {
    app.post("/invoices/2/lines")
        .header("x-kumi-actor", ADA)
        .json(json!({ "description": "Test", "quantity": 1, "unit_price": 100 }))
        .await
        .assert_not_found()
        .assert_json_path("error", "not_found");

    app.assert_database_count("lines", 3).await;
    app.assert_database_has("invoices", json!({ "id": 2, "total": 500 })).await;
}

#[laravel::test(app = app_with_two_users)]
async fn a_blank_description_a_zero_quantity_and_a_negative_price_are_rejected(app: Application) {
    for body in [
        json!({ "description": "   ", "quantity": 1, "unit_price": 100 }),
        json!({ "description": "Test", "quantity": 0, "unit_price": 100 }),
        json!({ "description": "Test", "quantity": 1, "unit_price": -1 }),
    ] {
        app.post("/invoices/1/lines")
            .header("x-kumi-actor", ADA)
            .json(body)
            .await
            .assert_unprocessable()
            .assert_json_path("error", "invalid");
    }

    app.assert_database_count("lines", 3).await;
}

#[laravel::test(app = app_with_two_users)]
async fn a_failure_after_the_insert_leaves_no_line_and_the_old_total(app: Application) -> laravel::Result<()> {
    db::query!("CREATE TRIGGER total_fails BEFORE UPDATE ON invoices BEGIN SELECT RAISE(ABORT, 'forced by the test'); END")
        .statement()
        .await?;

    app.post("/invoices/1/lines")
        .header("x-kumi-actor", ADA)
        .json(json!({ "description": "Test", "quantity": 1, "unit_price": 100 }))
        .await
        .assert_internal_server_error();

    app.assert_database_count("lines", 3).await;
    app.assert_database_has("invoices", json!({ "id": 1, "total": 153450 })).await;

    Ok(())
}
