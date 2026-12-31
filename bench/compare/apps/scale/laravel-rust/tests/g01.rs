//! The tests of the g01 domain: a module per endpoint, three tests each, every test on a
//! database of its own, in memory, with its own row.
use laravel::db;
use laravel::testing::prelude::*;

mod s003 {
    use super::*;

    #[laravel::test]
    async fn adds_and_posts(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO products (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        let response = app.post("/g01/s003/1").header("x-kumi-actor", "7:user").json(json!({ "amount": 50, "note": "a" })).await;

        response.assert_ok();
        assert_eq!(response.text(), r#"{"id":1,"total":150,"entries":1}"#);
        app.assert_database_has("products", json!({ "id": 1, "amount": 150 })).await;

        Ok(())
    }

    #[laravel::test]
    async fn hides_other_owners(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO products (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')").insert().await?;

        app.post("/g01/s003/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 50, "note": "a" }))
            .await
            .assert_not_found()
            .assert_json_path("error", "not_found");

        Ok(())
    }

    #[laravel::test]
    async fn rejects_a_zero_change(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO products (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        app.post("/g01/s003/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 0, "note": "a" }))
            .await
            .assert_unprocessable()
            .assert_json_path("error", "zero_amount");

        Ok(())
    }
}

mod s004 {
    use super::*;

    #[laravel::test]
    async fn adds_and_posts(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO orders (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        let response = app.post("/g01/s004/1").header("x-kumi-actor", "7:user").json(json!({ "amount": 50, "note": "a" })).await;

        response.assert_ok();
        assert_eq!(response.text(), r#"{"id":1,"total":150,"entries":1}"#);
        app.assert_database_has("orders", json!({ "id": 1, "amount": 150 })).await;

        Ok(())
    }

    #[laravel::test]
    async fn hides_other_owners(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO orders (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')").insert().await?;

        app.post("/g01/s004/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 50, "note": "a" }))
            .await
            .assert_not_found()
            .assert_json_path("error", "not_found");

        Ok(())
    }

    #[laravel::test]
    async fn rejects_a_zero_change(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO orders (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        app.post("/g01/s004/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 0, "note": "a" }))
            .await
            .assert_unprocessable()
            .assert_json_path("error", "zero_amount");

        Ok(())
    }
}

mod s005 {
    use super::*;

    #[laravel::test]
    async fn adds_and_posts(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO payments (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        let response = app.post("/g01/s005/1").header("x-kumi-actor", "7:user").json(json!({ "amount": 50, "note": "a" })).await;

        response.assert_ok();
        assert_eq!(response.text(), r#"{"id":1,"total":150,"entries":1}"#);
        app.assert_database_has("payments", json!({ "id": 1, "amount": 150 })).await;

        Ok(())
    }

    #[laravel::test]
    async fn hides_other_owners(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO payments (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')").insert().await?;

        app.post("/g01/s005/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 50, "note": "a" }))
            .await
            .assert_not_found()
            .assert_json_path("error", "not_found");

        Ok(())
    }

    #[laravel::test]
    async fn rejects_a_zero_change(app: Application) -> laravel::Result<()> {
        db::query!("INSERT INTO payments (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')").insert().await?;

        app.post("/g01/s005/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({ "amount": 0, "note": "a" }))
            .await
            .assert_unprocessable()
            .assert_json_path("error", "zero_amount");

        Ok(())
    }
}
