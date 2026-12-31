//! The tests of the g00 domain: a module per endpoint, three tests each, every test on a
//! database of its own, in memory, with its own row.
use laravel::db;
use laravel::testing::prelude::*;

mod s000 {
    use super::*;

    #[laravel::test]
    async fn adds_and_posts(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        let response = app.post("/g00/s000/1").header("x-kumi-actor", "7:user").json(json!({ "amount": 50, "note": "a" })).await;

        response.assert_ok();
        assert_eq!(response.text(), r#"{"id":1,"total":150,"entries":1}"#);
        app.assert_database_has("invoices", json!({ "id": 1, "amount": 150 })).await;

        Ok(())
    }

    #[laravel::test]
    async fn hides_other_owners(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')").insert().await?;

        app.post("/g00/s000/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 50, "note": "a" }))
            .await
            .assert_not_found()
            .assert_json_path("error", "not_found");

        Ok(())
    }

    #[laravel::test]
    async fn rejects_a_zero_change(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        app.post("/g00/s000/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 0, "note": "a" }))
            .await
            .assert_unprocessable()
            .assert_json_path("error", "zero_amount");

        Ok(())
    }
}

mod s001 {
    use super::*;

    #[laravel::test]
    async fn adds_and_posts(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO contracts (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        let response = app.post("/g00/s001/1").header("x-kumi-actor", "7:user").json(json!({ "amount": 50, "note": "a" })).await;

        response.assert_ok();
        assert_eq!(response.text(), r#"{"id":1,"total":150,"entries":1}"#);
        app.assert_database_has("contracts", json!({ "id": 1, "amount": 150 })).await;

        Ok(())
    }

    #[laravel::test]
    async fn hides_other_owners(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO contracts (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')").insert().await?;

        app.post("/g00/s001/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 50, "note": "a" }))
            .await
            .assert_not_found()
            .assert_json_path("error", "not_found");

        Ok(())
    }

    #[laravel::test]
    async fn rejects_a_zero_change(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO contracts (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        app.post("/g00/s001/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 0, "note": "a" }))
            .await
            .assert_unprocessable()
            .assert_json_path("error", "zero_amount");

        Ok(())
    }
}

mod s002 {
    use super::*;

    #[laravel::test]
    async fn adds_and_posts(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO customers (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        let response = app.post("/g00/s002/1").header("x-kumi-actor", "7:user").json(json!({ "amount": 50, "note": "a" })).await;

        response.assert_ok();
        assert_eq!(response.text(), r#"{"id":1,"total":150,"entries":1}"#);
        app.assert_database_has("customers", json!({ "id": 1, "amount": 150 })).await;

        Ok(())
    }

    #[laravel::test]
    async fn hides_other_owners(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO customers (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')").insert().await?;

        app.post("/g00/s002/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 50, "note": "a" }))
            .await
            .assert_not_found()
            .assert_json_path("error", "not_found");

        Ok(())
    }

    #[laravel::test]
    async fn rejects_a_zero_change(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO customers (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        app.post("/g00/s002/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 0, "note": "a" }))
            .await
            .assert_unprocessable()
            .assert_json_path("error", "zero_amount");

        Ok(())
    }
}
