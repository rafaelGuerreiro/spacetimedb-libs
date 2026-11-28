//! Input validation that returns `DbError` with the field name in the message.

use spacetimedb::{AuthCtx, ProcedureContext, ReducerContext, Uuid};
use std::fmt::Display;
use stdb_error::{DbError, DbResult, ErrorMapper, ResultExt};
use thiserror::Error;

/// Checks the byte length of a string between `min_length` and `max_length`.
/// An empty value fails as required when `min_length` is above zero.
pub fn validate_str(name: impl Display, value: &str, min_length: u64, max_length: u64) -> DbResult<()> {
    let len = value.len() as u64;
    if min_length > 0 && value.is_empty() {
        Err(ValidationError::required_field(name))
    } else if len < min_length {
        Err(ValidationError::field_too_small(name, min_length))
    } else if len > max_length {
        Err(ValidationError::field_too_large(name, max_length))
    } else {
        Ok(())
    }
}

/// Rejects the nil and max uuids.
pub fn validate_uuid(name: impl Display, uuid: &Uuid) -> DbResult<()> {
    if *uuid == Uuid::NIL || *uuid == Uuid::MAX {
        return Err(ValidationError::invalid_uuid(name));
    }

    Ok(())
}

macro_rules! impl_validate_numeric {
    ($display:tt, $type:ty) => {
        /// Checks that the value is between `min_value` and `max_value`, inclusive.
        pub fn $display(name: impl Display, value: $type, min_value: $type, max_value: $type) -> DbResult<()> {
            if value < min_value {
                Err(ValidationError::field_too_small(name, min_value))
            } else if value > max_value {
                Err(ValidationError::field_too_large(name, max_value))
            } else {
                Ok(())
            }
        }
    };
}

impl_validate_numeric!(validate_u8, u8);
impl_validate_numeric!(validate_u16, u16);
impl_validate_numeric!(validate_u32, u32);
impl_validate_numeric!(validate_u64, u64);
impl_validate_numeric!(validate_u128, u128);
impl_validate_numeric!(validate_usize, usize);

impl_validate_numeric!(validate_i8, i8);
impl_validate_numeric!(validate_i16, i16);
impl_validate_numeric!(validate_i32, i32);
impl_validate_numeric!(validate_i64, i64);
impl_validate_numeric!(validate_i128, i128);
impl_validate_numeric!(validate_isize, isize);

/// Access checks for reducer and procedure contexts.
pub trait ValidateExt {
    /// Fails with a forbidden error unless the caller is the module itself.
    fn require_internal_access(&self) -> DbResult<()>;
}

impl ValidateExt for ReducerContext {
    fn require_internal_access(&self) -> DbResult<()> {
        require_internal(self.sender_auth())
    }
}

fn require_internal(auth: &AuthCtx) -> DbResult<()> {
    if !auth.is_internal() {
        return Err("internal access required").map_forbidden();
    }

    Ok(())
}

impl ValidateExt for ProcedureContext {
    fn require_internal_access(&self) -> DbResult<()> {
        if self.sender() != self.database_identity() {
            return Err("internal access required").map_forbidden();
        }

        Ok(())
    }
}

/// Input validation failures. Each one reaches the client as a validation `DbError`.
#[derive(Debug, Error)]
pub enum ValidationError {
    /// The field is empty.
    #[error("Field '{0}' is required")]
    RequiredField(String),

    /// The field is below its minimum.
    #[error("Field '{0}' must be at least {1}")]
    FieldTooSmall(String, String),

    /// The field is above its maximum.
    #[error("Field '{0}' must be at most {1}")]
    FieldTooLarge(String, String),

    /// The field is not a usable uuid.
    #[error("Field '{0}' must be a valid UUID")]
    InvalidUuid(String),

    /// The field value is already taken.
    #[error("Field '{0}' must be unique")]
    FieldDuplicated(String),

    /// The field breaks a rule with no variant of its own.
    #[error("Field '{0}' {1}")]
    FieldInvalid(String, String),
}

impl ValidationError {
    /// Builds the error for a missing field.
    pub fn required_field(name: impl Display) -> DbError {
        ValidationError::RequiredField(name.to_string()).map_validation_error()
    }

    /// Builds the error for a field below its minimum.
    pub fn field_too_small(name: impl Display, min_length: impl Display) -> DbError {
        ValidationError::FieldTooSmall(name.to_string(), min_length.to_string()).map_validation_error()
    }

    /// Builds the error for a field above its maximum.
    pub fn field_too_large(name: impl Display, max_length: impl Display) -> DbError {
        ValidationError::FieldTooLarge(name.to_string(), max_length.to_string()).map_validation_error()
    }

    /// Builds the error for an unusable uuid.
    pub fn invalid_uuid(name: impl Display) -> DbError {
        ValidationError::InvalidUuid(name.to_string()).map_validation_error()
    }

    /// Builds the error for a duplicated field value.
    pub fn field_duplicated(name: impl Display) -> DbError {
        ValidationError::FieldDuplicated(name.to_string()).map_validation_error()
    }

    /// For rules with no variant of their own. `requirement` completes "Field 'x' ...", for example "must start with https://".
    pub fn field_invalid(name: impl Display, requirement: impl Display) -> DbError {
        ValidationError::FieldInvalid(name.to_string(), requirement.to_string()).map_validation_error()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_internal_access_accepts_internal_caller() {
        assert!(ReducerContext::__dummy().require_internal_access().is_ok());
    }

    #[test]
    fn require_internal_rejects_external_caller_with_e403() {
        let auth = AuthCtx::from_jwt_payload(r#"{"iss":"issuer","sub":"subject"}"#.to_string());

        assert_eq!(
            require_internal(&auth).unwrap_err().to_string(),
            "E403: internal access required"
        );
    }

    #[test]
    fn validate_uuid_rejects_sentinels() {
        assert!(validate_uuid("id", &Uuid::NIL).is_err());
        assert!(validate_uuid("id", &Uuid::MAX).is_err());
    }

    #[test]
    fn field_duplicated_is_a_validation_error_with_the_field_name() {
        assert_eq!(
            ValidationError::field_duplicated("names[1]").to_string(),
            "E418: Field 'names[1]' must be unique"
        );
    }

    #[test]
    fn field_invalid_puts_the_field_name_before_the_requirement() {
        assert_eq!(
            ValidationError::field_invalid("url", "must start with https://").to_string(),
            "E418: Field 'url' must start with https://"
        );
    }

    #[test]
    fn validate_uuid_accepts_regular_uuid() {
        let uuid = Uuid::parse_str("0197f231-554c-7001-8203-040506070809").unwrap();
        assert!(validate_uuid("id", &uuid).is_ok());
    }
}
