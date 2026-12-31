use laravel::auth::{Authenticatable, RequestGuard};
use laravel::container::singleton;
use laravel::hash::PasswordHash;
use laravel::prelude::*;

/// The caller, as the `x-kumi-actor: <user id>:user` header names them. No row is read for it.
#[derive(Debug, Clone)]
pub struct Actor {
    pub id: i64,
}

impl Authenticatable for Actor {
    type Id = i64;

    fn auth_id(&self) -> i64 {
        self.id
    }

    fn auth_password(&self) -> Option<&PasswordHash> {
        None
    }

    fn remember_token(&self) -> Option<&str> {
        None
    }
}

#[singleton]
pub struct ActorHeader;

impl RequestGuard for ActorHeader {
    type User = Actor;

    async fn user(&self, request: &Request) -> laravel::Result<Option<Actor>> {
        Ok(request
            .header("x-kumi-actor")
            .and_then(|value| value.split_once(':'))
            .and_then(|(id, _role)| id.parse().ok())
            .map(|id| Actor { id }))
    }
}
