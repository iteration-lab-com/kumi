use laravel::prelude::*;
use laravel::queue::{Queueable, job};
use laravel::{db, mail};

use crate::mail::Welcome;

/// Sends a new account its welcome mail, then records that it was sent.
#[derive(Queueable)]
pub struct SendWelcome {
    pub account_id: i64,
}

#[derive(db::FromRow)]
struct Account {
    email: String,
    name: String,
}

#[job]
impl SendWelcome {
    async fn handle(self) -> laravel::Result<()> {
        let id = self.account_id;
        let account: Account = db::query!("SELECT email, name FROM accounts WHERE id = {id}")
            .select_one_as()
            .await?
            .or_abort(404)?;

        mail::to(account.email.as_str()).send(Welcome { account_id: id, name: account.name }).await?;

        db::query!("UPDATE accounts SET welcomed = 1 WHERE id = {id}").update().await?;

        Ok(())
    }
}
