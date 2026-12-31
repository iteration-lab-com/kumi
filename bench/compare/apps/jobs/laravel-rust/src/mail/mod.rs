pub mod smtp;

use laravel::mail::{Mailable, Message};

/// The mail a new account gets.
pub struct Welcome {
    pub account_id: i64,
    pub name: String,
}

impl Mailable for Welcome {
    fn build(&self) -> laravel::Result<Message> {
        Ok(Message::new()
            .subject(format!("Welcome, {}", self.name))
            .text(format!("Hello {}, your account {} is ready.", self.name, self.account_id))
            .header("X-Account", self.account_id.to_string()))
    }
}
