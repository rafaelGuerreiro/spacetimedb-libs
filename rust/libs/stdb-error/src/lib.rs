use std::fmt::Display;
use thiserror::Error;

pub type DbResult<T> = Result<T, DbError>;

#[derive(Debug, Error)]
pub enum DbError {
    /// 400 Bad Request - Client sent an invalid request
    #[error("E400: {0}")]
    BadRequest(String),

    /// 401 Unauthorized - Client needs to authenticate
    #[error("E401: {0}")]
    Unauthorized(String),

    /// 403 Forbidden - Client doesn't have access rights
    #[error("E403: {0}")]
    Forbidden(String),

    /// 404 Not Found - Resource not found
    #[error("E404: {0}")]
    NotFound(String),

    /// 409 Conflict - Request couldn't be completed due to conflict
    #[error("E409: {0}")]
    Conflict(String),

    /// 418 I'm a teapot - Used for validation errors
    #[error("E418: {0}")]
    Validation(String),

    /// 429 Too Many Requests - Rate limiting
    #[error("E429: {0}")]
    RateLimited(String),

    /// 500 Internal Server Error - Server encountered an unexpected condition
    #[error("E500: {0}")]
    Internal(String),
}

impl DbError {
    pub fn unauthorized() -> Self {
        DbError::Unauthorized("Unauthorized".to_string())
    }

    pub fn internal(message: impl Into<String>) -> Self {
        DbError::Internal(message.into())
    }
}

/// Trait to provide a fluent API for mapping domain-specific errors to DbError
pub trait ErrorMapper {
    /// Maps the error to DbError::BadRequest
    fn map_bad_request(self) -> DbError;
    fn map_bad_request_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Unauthorized
    fn map_unauthorized(self) -> DbError;
    fn map_unauthorized_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Forbidden
    fn map_forbidden(self) -> DbError;
    fn map_forbidden_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::NotFound
    fn map_not_found(self) -> DbError;
    fn map_not_found_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Conflict
    fn map_conflict(self) -> DbError;
    fn map_conflict_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Validation
    fn map_validation(self) -> DbError;
    fn map_validation_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::RateLimited
    fn map_rate_limited(self) -> DbError;
    fn map_rate_limited_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Internal
    fn map_internal(self) -> DbError;
    fn map_internal_ctx(self, error_ctx: impl Display) -> DbError;
}

impl<E> ErrorMapper for E
where
    E: Display,
{
    fn map_bad_request(self) -> DbError {
        DbError::BadRequest(self.to_string())
    }

    fn map_bad_request_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::BadRequest(format!("{}: {}", error_ctx, self))
    }

    fn map_unauthorized(self) -> DbError {
        DbError::Unauthorized(self.to_string())
    }

    fn map_unauthorized_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Unauthorized(format!("{}: {}", error_ctx, self))
    }

    fn map_forbidden(self) -> DbError {
        DbError::Forbidden(self.to_string())
    }

    fn map_forbidden_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Forbidden(format!("{}: {}", error_ctx, self))
    }

    fn map_not_found(self) -> DbError {
        DbError::NotFound(self.to_string())
    }

    fn map_not_found_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::NotFound(format!("{}: {}", error_ctx, self))
    }

    fn map_conflict(self) -> DbError {
        DbError::Conflict(self.to_string())
    }

    fn map_conflict_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Conflict(format!("{}: {}", error_ctx, self))
    }

    fn map_validation(self) -> DbError {
        DbError::Validation(self.to_string())
    }

    fn map_validation_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Validation(format!("{}: {}", error_ctx, self))
    }

    fn map_rate_limited(self) -> DbError {
        DbError::RateLimited(self.to_string())
    }

    fn map_rate_limited_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::RateLimited(format!("{}: {}", error_ctx, self))
    }

    fn map_internal(self) -> DbError {
        DbError::Internal(self.to_string())
    }

    fn map_internal_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Internal(format!("{}: {}", error_ctx, self))
    }
}

/// Extension trait for Result<T, E> to make error mapping more ergonomic
pub trait ResultExt<T, E: Display> {
    /// Maps an error to DbError::BadRequest
    fn map_bad_request(self) -> DbResult<T>;
    fn map_bad_request_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Unauthorized
    fn map_unauthorized(self) -> DbResult<T>;
    fn map_unauthorized_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Forbidden
    fn map_forbidden(self) -> DbResult<T>;
    fn map_forbidden_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::NotFound
    fn map_not_found(self) -> DbResult<T>;
    fn map_not_found_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Conflict
    fn map_conflict(self) -> DbResult<T>;
    fn map_conflict_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Validation
    fn map_validation(self) -> DbResult<T>;
    fn map_validation_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::RateLimited
    fn map_rate_limited(self) -> DbResult<T>;
    fn map_rate_limited_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Internal
    fn map_internal(self) -> DbResult<T>;
    fn map_internal_ctx(self, error_ctx: impl Display) -> DbResult<T>;
}

impl<T, E> ResultExt<T, E> for Result<T, E>
where
    E: Display,
{
    fn map_bad_request(self) -> DbResult<T> {
        self.map_err(|e| e.map_bad_request())
    }

    fn map_bad_request_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_bad_request_ctx(error_ctx))
    }

    fn map_unauthorized(self) -> DbResult<T> {
        self.map_err(|e| e.map_unauthorized())
    }

    fn map_unauthorized_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_unauthorized_ctx(error_ctx))
    }

    fn map_forbidden(self) -> DbResult<T> {
        self.map_err(|e| e.map_forbidden())
    }

    fn map_forbidden_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_forbidden_ctx(error_ctx))
    }

    fn map_not_found(self) -> DbResult<T> {
        self.map_err(|e| e.map_not_found())
    }

    fn map_not_found_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_not_found_ctx(error_ctx))
    }

    fn map_conflict(self) -> DbResult<T> {
        self.map_err(|e| e.map_conflict())
    }

    fn map_conflict_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_conflict_ctx(error_ctx))
    }

    fn map_validation(self) -> DbResult<T> {
        self.map_err(|e| e.map_validation())
    }

    fn map_validation_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_validation_ctx(error_ctx))
    }

    fn map_rate_limited(self) -> DbResult<T> {
        self.map_err(|e| e.map_rate_limited())
    }

    fn map_rate_limited_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_rate_limited_ctx(error_ctx))
    }

    fn map_internal(self) -> DbResult<T> {
        self.map_err(|e| e.map_internal())
    }

    fn map_internal_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_internal_ctx(error_ctx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Like `anyhow::Error`: implements `Display` but not `std::error::Error`.
    struct DisplayOnly;

    impl Display for DisplayOnly {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("rng exhausted")
        }
    }

    #[test]
    fn maps_display_only_errors_with_context() {
        let result: Result<(), DisplayOnly> = Err(DisplayOnly);
        let err = result.map_internal_ctx("failed to generate uuid v4").unwrap_err();
        assert_eq!(err.to_string(), "E500: failed to generate uuid v4: rng exhausted");
    }
}
