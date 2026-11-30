use std::fmt::Display;
use stdb_error::{DbError, ErrorMapper};
use thiserror::Error;

/// Input validation failures. Each one reaches the client as a validation `DbError`.
///
/// The first field of every variant is the subject: `Field 'x'` for a named rule, or the kind of value
/// (`string`, `number`, `uuid`, `list`) for an unnamed one.
#[derive(Debug, Error)]
pub enum ValidationError {
    /// The value is empty.
    #[error("{0} is required")]
    RequiredField(String),

    /// The value is below its minimum.
    #[error("{0} must be at least {1}")]
    FieldTooSmall(String, String),

    /// The value is above its maximum.
    #[error("{0} must be at most {1}")]
    FieldTooLarge(String, String),

    /// The value is not a usable uuid.
    #[error("{0} must be a valid UUID")]
    InvalidUuid(String),

    /// The value is already taken.
    #[error("{0} must be unique")]
    FieldDuplicated(String),

    /// The value breaks a rule with no variant of its own.
    #[error("{0} {1}")]
    FieldInvalid(String, String),

    /// The text holds control characters.
    #[error("{0} cannot contain control characters")]
    ControlCharacters(String),

    /// The text does not match the required pattern. The message never shows the pattern or the value.
    #[error("{0} has an invalid format")]
    InvalidFormat(String),

    /// The list holds more items than allowed.
    #[error("{0} must have at most {1} items")]
    TooManyItems(String, String),
}

impl ValidationError {
    /// Builds the error for a missing field.
    pub fn required_field(name: impl Display) -> DbError {
        Self::RequiredField(field(name)).map_validation_error()
    }

    /// Builds the error for a field below its minimum.
    pub fn field_too_small(name: impl Display, min_length: impl Display) -> DbError {
        Self::FieldTooSmall(field(name), min_length.to_string()).map_validation_error()
    }

    /// Builds the error for a field above its maximum.
    pub fn field_too_large(name: impl Display, max_length: impl Display) -> DbError {
        Self::FieldTooLarge(field(name), max_length.to_string()).map_validation_error()
    }

    /// Builds the error for an unusable uuid.
    pub fn invalid_uuid(name: impl Display) -> DbError {
        Self::InvalidUuid(field(name)).map_validation_error()
    }

    /// Builds the error for a duplicated field value.
    pub fn field_duplicated(name: impl Display) -> DbError {
        Self::FieldDuplicated(field(name)).map_validation_error()
    }

    /// For rules with no variant of their own. `requirement` completes "Field 'x' ...", for example "must start with https://".
    pub fn field_invalid(name: impl Display, requirement: impl Display) -> DbError {
        Self::FieldInvalid(field(name), requirement.to_string()).map_validation_error()
    }

    /// Builds the error for a field with control characters.
    pub fn control_characters(name: impl Display) -> DbError {
        Self::ControlCharacters(field(name)).map_validation_error()
    }

    /// Builds the error for a field that does not match its pattern.
    pub fn invalid_format(name: impl Display) -> DbError {
        Self::InvalidFormat(field(name)).map_validation_error()
    }

    /// Builds the error for a list with too many items.
    pub fn too_many_items(name: impl Display, max_items: impl Display) -> DbError {
        Self::TooManyItems(field(name), max_items.to_string()).map_validation_error()
    }
}

fn field(name: impl Display) -> String {
    format!("Field '{name}'")
}

/// What a rule calls the value in an error: its name, a list position, or nothing.
#[derive(Debug, Clone, Copy)]
pub enum Name<'a> {
    /// No name was set. Errors call the value by its kind, for example `string`.
    Unnamed,
    /// The name set with `.name()`.
    Field(&'a str),
    /// An item of a list, shown as `name[index]`, or as `item[index]` when the list has no name.
    Item(Option<&'a str>, usize),
}

impl Name<'_> {
    fn subject(self, kind: &str) -> String {
        match self {
            Name::Unnamed => kind.to_string(),
            Name::Field(name) => field(name),
            Name::Item(Some(name), index) => field(format_args!("{name}[{index}]")),
            Name::Item(None, index) => format!("item[{index}]"),
        }
    }

    pub(crate) fn required(self, kind: &str) -> DbError {
        ValidationError::RequiredField(self.subject(kind)).map_validation_error()
    }

    pub(crate) fn too_small(self, kind: &str, min: impl Display, unit: &str) -> DbError {
        ValidationError::FieldTooSmall(self.subject(kind), self.limit(min, unit)).map_validation_error()
    }

    pub(crate) fn too_large(self, kind: &str, max: impl Display, unit: &str) -> DbError {
        ValidationError::FieldTooLarge(self.subject(kind), self.limit(max, unit)).map_validation_error()
    }

    fn limit(self, limit: impl Display, unit: &str) -> String {
        match self {
            Name::Field(_) | Name::Item(Some(_), _) => limit.to_string(),
            Name::Unnamed | Name::Item(None, _) if unit.is_empty() => limit.to_string(),
            Name::Unnamed | Name::Item(None, _) => format!("{limit} {unit}"),
        }
    }

    pub(crate) fn invalid_uuid(self) -> DbError {
        ValidationError::InvalidUuid(self.subject("uuid")).map_validation_error()
    }

    pub(crate) fn duplicated(self, kind: &str) -> DbError {
        ValidationError::FieldDuplicated(self.subject(kind)).map_validation_error()
    }

    pub(crate) fn control_characters(self) -> DbError {
        ValidationError::ControlCharacters(self.subject("string")).map_validation_error()
    }

    #[cfg(feature = "regex")]
    pub(crate) fn invalid_format(self) -> DbError {
        ValidationError::InvalidFormat(self.subject("string")).map_validation_error()
    }

    pub(crate) fn too_many_items(self, max_items: usize) -> DbError {
        ValidationError::TooManyItems(self.subject("list"), max_items.to_string()).map_validation_error()
    }

    #[cfg(feature = "regex")]
    pub(crate) fn invalid_pattern(self) -> DbError {
        DbError::internal(match self {
            Name::Unnamed => "invalid validation pattern for string".to_string(),
            Name::Field(name) => format!("invalid validation pattern for field '{name}'"),
            Name::Item(Some(name), index) => format!("invalid validation pattern for field '{name}[{index}]'"),
            Name::Item(None, index) => format!("invalid validation pattern for item[{index}]"),
        })
    }
}
