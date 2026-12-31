use laravel::errors::Status;
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use serde_json::json;

/// A change of nothing: refused by every endpoint, with a code of its own.
#[derive(Debug, thiserror::Error, Status)]
#[error("The amount must not be zero.")]
#[status(422)]
pub struct ZeroAmount;

/// Gives every JSON error the `error` code this API's clients read, next to Laravel's own `message`
/// (and `errors` for invalid input).
pub fn as_this_api_answers(response: Response, error: &laravel::Error, request: &Request) -> Response {
    if !request.expects_json() {
        return response;
    }
    let status = error.status();
    let code = match status.as_u16() {
        _ if error.is::<ZeroAmount>() => "zero_amount",
        401 => "unauthorized",
        404 => "not_found",
        400 | 422 => "invalid",
        500.. => "internal",
        _ => "error",
    };
    let body = match error.downcast_ref::<InvalidInput>() {
        Some(invalid) => {
            let first = invalid.errors().values().flatten().next().cloned().unwrap_or_default();
            json!({ "error": code, "message": first, "errors": invalid.errors() })
        }
        None if error.is::<ZeroAmount>() => json!({ "error": code, "message": ZeroAmount.to_string() }),
        None => json!({ "error": code, "message": status.canonical_reason().unwrap_or("Error") }),
    };

    (status, Json(body)).into_response()
}
