use laravel::config::Section;
use laravel::db;
use laravel::prelude::*;
use serde::Serialize;

use crate::config::writes::Writes;
use crate::http::errors::Taken;
use crate::jobs::SendWelcome;

/// A sign-up. Laravel trims both fields before these rules see them.
#[laravel::input]
#[validate(anyone)]
pub struct SignUp {
    #[transform(lowercase)]
    #[validate(required, min_length(3), regex(r"\A[^@]+@[^@]+\z"), max_length(200))] // bench-edit
    email: String,
    #[validate(required, max_length(100))]
    name: String,
}

#[derive(Serialize)]
pub struct Created {
    id: i64,
}

/// Stores the account and queues its welcome mail. The job is pushed when the transaction has committed.
pub async fn store(writes: Section<Writes>, Valid(input): Valid<SignUp>) -> laravel::Result<Json<Created>> {
    let connection = match writes.connection.as_deref() {
        Some(name) if !name.is_empty() => db::connection(name)?,
        _ => db::default_connection()?,
    };
    let id = connection.transaction(async |tx| create(tx, &input.email, &input.name).await).await?;

    Ok(Json(Created { id }))
}

/// What a sign-up does inside its transaction: the account's row, then its welcome job.
pub async fn create(tx: &mut db::AnyTransaction<'_>, email: &str, name: &str) -> laravel::Result<i64> {
    let now = crate::now_ms();
    let inserted = db::query!(
        tx,
        "INSERT INTO accounts (email, name, created_ms, last_seen_ms, welcomed, dormant) \
         VALUES ({email}, {name}, {now}, {now}, 0, 0) RETURNING id"
    )
    .insert_returning_id()
    .await;
    let id = match inserted {
        Ok(id) => id.or_abort(500)?,
        Err(error) if db::is_unique_violation(&error) => return Err(Taken.into()),
        Err(error) => return Err(error),
    };

    SendWelcome { account_id: id }.dispatch().await?;

    Ok(id)
}
