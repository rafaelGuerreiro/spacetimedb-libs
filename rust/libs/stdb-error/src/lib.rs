//! The error type shared by SpacetimeDB reducers and the extension traits that build it.

use std::fmt::Display;
use thiserror::Error;

/// Result of a fallible reducer or helper.
pub type DbResult<T> = Result<T, DbError>;

/// Error returned to clients, with one variant per HTTP-like status code.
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
    /// 401 with a generic message.
    pub fn unauthorized() -> Self {
        DbError::Unauthorized("Unauthorized".to_string())
    }

    /// 401 that names the sender and the reason.
    pub fn unauthorized_for(sender: impl Display, reason: impl Into<String>) -> Self {
        DbError::Unauthorized(format!("Unauthorized (sender={sender}): {}", reason.into()))
    }

    /// 500 with the given message.
    pub fn internal(message: impl Into<String>) -> Self {
        DbError::Internal(message.into())
    }
}

/// Trait to provide a fluent API for mapping domain-specific errors to DbError
pub trait ErrorMapper {
    /// Maps the error to DbError::BadRequest
    fn map_bad_request_error(self) -> DbError;
    /// Same as the variant above, with context prepended to the message.
    fn map_bad_request_error_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Unauthorized
    fn map_unauthorized_error(self) -> DbError;
    /// Same as the variant above, with context prepended to the message.
    fn map_unauthorized_error_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Forbidden
    fn map_forbidden_error(self) -> DbError;
    /// Same as the variant above, with context prepended to the message.
    fn map_forbidden_error_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::NotFound
    fn map_not_found_error(self) -> DbError;
    /// Same as the variant above, with context prepended to the message.
    fn map_not_found_error_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Conflict
    fn map_conflict_error(self) -> DbError;
    /// Same as the variant above, with context prepended to the message.
    fn map_conflict_error_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Validation
    fn map_validation_error(self) -> DbError;
    /// Same as the variant above, with context prepended to the message.
    fn map_validation_error_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::RateLimited
    fn map_rate_limited_error(self) -> DbError;
    /// Same as the variant above, with context prepended to the message.
    fn map_rate_limited_error_ctx(self, error_ctx: impl Display) -> DbError;

    /// Maps the error to DbError::Internal
    fn map_internal_error(self) -> DbError;
    /// Same as the variant above, with context prepended to the message.
    fn map_internal_error_ctx(self, error_ctx: impl Display) -> DbError;
}

impl<E> ErrorMapper for E
where
    E: Display,
{
    fn map_bad_request_error(self) -> DbError {
        DbError::BadRequest(self.to_string())
    }

    fn map_bad_request_error_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::BadRequest(format!("{}: {}", error_ctx, self))
    }

    fn map_unauthorized_error(self) -> DbError {
        DbError::Unauthorized(self.to_string())
    }

    fn map_unauthorized_error_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Unauthorized(format!("{}: {}", error_ctx, self))
    }

    fn map_forbidden_error(self) -> DbError {
        DbError::Forbidden(self.to_string())
    }

    fn map_forbidden_error_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Forbidden(format!("{}: {}", error_ctx, self))
    }

    fn map_not_found_error(self) -> DbError {
        DbError::NotFound(self.to_string())
    }

    fn map_not_found_error_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::NotFound(format!("{}: {}", error_ctx, self))
    }

    fn map_conflict_error(self) -> DbError {
        DbError::Conflict(self.to_string())
    }

    fn map_conflict_error_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Conflict(format!("{}: {}", error_ctx, self))
    }

    fn map_validation_error(self) -> DbError {
        DbError::Validation(self.to_string())
    }

    fn map_validation_error_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Validation(format!("{}: {}", error_ctx, self))
    }

    fn map_rate_limited_error(self) -> DbError {
        DbError::RateLimited(self.to_string())
    }

    fn map_rate_limited_error_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::RateLimited(format!("{}: {}", error_ctx, self))
    }

    fn map_internal_error(self) -> DbError {
        DbError::Internal(self.to_string())
    }

    fn map_internal_error_ctx(self, error_ctx: impl Display) -> DbError {
        DbError::Internal(format!("{}: {}", error_ctx, self))
    }
}

/// Extension trait for Result<T, E> to make error mapping more ergonomic
pub trait ResultExt<T, E: Display> {
    /// Maps an error to DbError::BadRequest
    fn map_bad_request(self) -> DbResult<T>;
    /// Same as the variant above, with context prepended to the message.
    fn map_bad_request_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Unauthorized
    fn map_unauthorized(self) -> DbResult<T>;
    /// Same as the variant above, with context prepended to the message.
    fn map_unauthorized_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Forbidden
    fn map_forbidden(self) -> DbResult<T>;
    /// Same as the variant above, with context prepended to the message.
    fn map_forbidden_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::NotFound
    fn map_not_found(self) -> DbResult<T>;
    /// Same as the variant above, with context prepended to the message.
    fn map_not_found_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Conflict
    fn map_conflict(self) -> DbResult<T>;
    /// Same as the variant above, with context prepended to the message.
    fn map_conflict_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Validation
    fn map_validation(self) -> DbResult<T>;
    /// Same as the variant above, with context prepended to the message.
    fn map_validation_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::RateLimited
    fn map_rate_limited(self) -> DbResult<T>;
    /// Same as the variant above, with context prepended to the message.
    fn map_rate_limited_ctx(self, error_ctx: impl Display) -> DbResult<T>;

    /// Maps an error to DbError::Internal
    fn map_internal(self) -> DbResult<T>;
    /// Same as the variant above, with context prepended to the message.
    fn map_internal_ctx(self, error_ctx: impl Display) -> DbResult<T>;
}

impl<T, E> ResultExt<T, E> for Result<T, E>
where
    E: Display,
{
    fn map_bad_request(self) -> DbResult<T> {
        self.map_err(ErrorMapper::map_bad_request_error)
    }

    fn map_bad_request_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_bad_request_error_ctx(error_ctx))
    }

    fn map_unauthorized(self) -> DbResult<T> {
        self.map_err(ErrorMapper::map_unauthorized_error)
    }

    fn map_unauthorized_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_unauthorized_error_ctx(error_ctx))
    }

    fn map_forbidden(self) -> DbResult<T> {
        self.map_err(ErrorMapper::map_forbidden_error)
    }

    fn map_forbidden_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_forbidden_error_ctx(error_ctx))
    }

    fn map_not_found(self) -> DbResult<T> {
        self.map_err(ErrorMapper::map_not_found_error)
    }

    fn map_not_found_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_not_found_error_ctx(error_ctx))
    }

    fn map_conflict(self) -> DbResult<T> {
        self.map_err(ErrorMapper::map_conflict_error)
    }

    fn map_conflict_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_conflict_error_ctx(error_ctx))
    }

    fn map_validation(self) -> DbResult<T> {
        self.map_err(ErrorMapper::map_validation_error)
    }

    fn map_validation_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_validation_error_ctx(error_ctx))
    }

    fn map_rate_limited(self) -> DbResult<T> {
        self.map_err(ErrorMapper::map_rate_limited_error)
    }

    fn map_rate_limited_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_rate_limited_error_ctx(error_ctx))
    }

    fn map_internal(self) -> DbResult<T> {
        self.map_err(ErrorMapper::map_internal_error)
    }

    fn map_internal_ctx(self, error_ctx: impl Display) -> DbResult<T> {
        self.map_err(|e| e.map_internal_error_ctx(error_ctx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DisplayOnly;

    impl Display for DisplayOnly {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("rng exhausted")
        }
    }

    #[test]
    fn display_uses_code_prefix_for_every_variant() {
        let cases = [
            (DbError::BadRequest("m".into()), "E400: m"),
            (DbError::Unauthorized("m".into()), "E401: m"),
            (DbError::Forbidden("m".into()), "E403: m"),
            (DbError::NotFound("m".into()), "E404: m"),
            (DbError::Conflict("m".into()), "E409: m"),
            (DbError::Validation("m".into()), "E418: m"),
            (DbError::RateLimited("m".into()), "E429: m"),
            (DbError::Internal("m".into()), "E500: m"),
        ];
        for (error, expected) in cases {
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn error_mapper_maps_every_variant_without_context() {
        assert_eq!(DisplayOnly.map_bad_request_error().to_string(), "E400: rng exhausted");
        assert_eq!(DisplayOnly.map_unauthorized_error().to_string(), "E401: rng exhausted");
        assert_eq!(DisplayOnly.map_forbidden_error().to_string(), "E403: rng exhausted");
        assert_eq!(DisplayOnly.map_not_found_error().to_string(), "E404: rng exhausted");
        assert_eq!(DisplayOnly.map_conflict_error().to_string(), "E409: rng exhausted");
        assert_eq!(DisplayOnly.map_validation_error().to_string(), "E418: rng exhausted");
        assert_eq!(DisplayOnly.map_rate_limited_error().to_string(), "E429: rng exhausted");
        assert_eq!(DisplayOnly.map_internal_error().to_string(), "E500: rng exhausted");
    }

    #[test]
    fn error_mapper_maps_every_variant_with_context() {
        assert_eq!(
            DisplayOnly.map_bad_request_error_ctx("c").to_string(),
            "E400: c: rng exhausted"
        );
        assert_eq!(
            DisplayOnly.map_unauthorized_error_ctx("c").to_string(),
            "E401: c: rng exhausted"
        );
        assert_eq!(DisplayOnly.map_forbidden_error_ctx("c").to_string(), "E403: c: rng exhausted");
        assert_eq!(DisplayOnly.map_not_found_error_ctx("c").to_string(), "E404: c: rng exhausted");
        assert_eq!(DisplayOnly.map_conflict_error_ctx("c").to_string(), "E409: c: rng exhausted");
        assert_eq!(
            DisplayOnly.map_validation_error_ctx("c").to_string(),
            "E418: c: rng exhausted"
        );
        assert_eq!(
            DisplayOnly.map_rate_limited_error_ctx("c").to_string(),
            "E429: c: rng exhausted"
        );
        assert_eq!(DisplayOnly.map_internal_error_ctx("c").to_string(), "E500: c: rng exhausted");
    }

    #[test]
    fn result_ext_maps_every_variant_without_context() {
        let err = || Err::<(), _>(DisplayOnly);
        assert_eq!(err().map_bad_request().unwrap_err().to_string(), "E400: rng exhausted");
        assert_eq!(err().map_unauthorized().unwrap_err().to_string(), "E401: rng exhausted");
        assert_eq!(err().map_forbidden().unwrap_err().to_string(), "E403: rng exhausted");
        assert_eq!(err().map_not_found().unwrap_err().to_string(), "E404: rng exhausted");
        assert_eq!(err().map_conflict().unwrap_err().to_string(), "E409: rng exhausted");
        assert_eq!(err().map_validation().unwrap_err().to_string(), "E418: rng exhausted");
        assert_eq!(err().map_rate_limited().unwrap_err().to_string(), "E429: rng exhausted");
        assert_eq!(err().map_internal().unwrap_err().to_string(), "E500: rng exhausted");
    }

    #[test]
    fn result_ext_maps_every_variant_with_context() {
        let err = || Err::<(), _>(DisplayOnly);
        assert_eq!(
            err().map_bad_request_ctx("c").unwrap_err().to_string(),
            "E400: c: rng exhausted"
        );
        assert_eq!(
            err().map_unauthorized_ctx("c").unwrap_err().to_string(),
            "E401: c: rng exhausted"
        );
        assert_eq!(
            err().map_forbidden_ctx("c").unwrap_err().to_string(),
            "E403: c: rng exhausted"
        );
        assert_eq!(
            err().map_not_found_ctx("c").unwrap_err().to_string(),
            "E404: c: rng exhausted"
        );
        assert_eq!(err().map_conflict_ctx("c").unwrap_err().to_string(), "E409: c: rng exhausted");
        assert_eq!(
            err().map_validation_ctx("c").unwrap_err().to_string(),
            "E418: c: rng exhausted"
        );
        assert_eq!(
            err().map_rate_limited_ctx("c").unwrap_err().to_string(),
            "E429: c: rng exhausted"
        );
        assert_eq!(err().map_internal_ctx("c").unwrap_err().to_string(), "E500: c: rng exhausted");
    }

    #[test]
    fn result_ext_keeps_ok_values() {
        let kept: DbResult<u8> = Ok::<u8, DisplayOnly>(7).map_conflict();
        assert_eq!(kept.unwrap(), 7);
    }

    #[test]
    fn unauthorized_without_sender_keeps_plain_message() {
        assert_eq!(DbError::unauthorized().to_string(), "E401: Unauthorized");
    }

    #[test]
    fn unauthorized_for_includes_sender_and_reason() {
        let error = DbError::unauthorized_for("abc123", "not an admin");
        assert_eq!(error.to_string(), "E401: Unauthorized (sender=abc123): not an admin");
    }

    #[test]
    fn internal_builds_internal_variant() {
        assert_eq!(DbError::internal("boom").to_string(), "E500: boom");
    }
}
