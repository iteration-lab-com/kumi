use crate::views::ErrorPage;
use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

#[derive(Debug)]
pub enum AppError {
    NotFound,
    Invalid(&'static str),
    Internal(String),
}

/// Every error is a page in the site's layout.
impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, title, message) = match &self {
            AppError::NotFound => (StatusCode::NOT_FOUND, "Not found", "This page does not exist."),
            AppError::Invalid(what) => (StatusCode::UNPROCESSABLE_ENTITY, "Invalid", *what),
            AppError::Internal(what) => {
                eprintln!("error: {what}");
                (StatusCode::INTERNAL_SERVER_ERROR, "Error", "Something went wrong on our side.")
            }
        };
        match (ErrorPage { title, message }).render() {
            Ok(page) => (status, Html(page)).into_response(),
            Err(_) => status.into_response(),
        }
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        AppError::Internal(e.to_string())
    }
}

impl From<deadpool_sqlite::PoolError> for AppError {
    fn from(e: deadpool_sqlite::PoolError) -> Self {
        AppError::Internal(e.to_string())
    }
}

impl From<deadpool_sqlite::InteractError> for AppError {
    fn from(e: deadpool_sqlite::InteractError) -> Self {
        AppError::Internal(e.to_string())
    }
}

impl From<askama::Error> for AppError {
    fn from(e: askama::Error) -> Self {
        AppError::Internal(e.to_string())
    }
}
