use crate::error::AppError;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;

/// The signed-in account, read from `x-kumi-actor: <account id>:user`.
pub struct Actor {
    pub id: i64,
}

impl<S: Send + Sync> FromRequestParts<S> for Actor {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parts
            .headers
            .get("x-kumi-actor")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(':'))
            .and_then(|(id, _role)| id.parse().ok())
            .map(|id| Actor { id })
            .ok_or(AppError::Unauthorized)
    }
}
