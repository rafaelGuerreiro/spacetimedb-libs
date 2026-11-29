//! Input validation that returns `DbError` with the field name in the message.
//!
//! Start with `ctx.validate()`, or [`validate()`] where there is no context. Pick a kind, add rules, then call
//! `.validate(value)`, which returns the checked value:
//!
//! ```
//! use stdb_validate::validate;
//!
//! # fn main() -> stdb_error::DbResult<()> {
//! let name = validate().string().name("name").trim().range(3..=20).no_control().validate("  Ada ")?;
//! assert_eq!(name, "Ada");
//!
//! let level = validate().number().name("level").range(1..=100).validate(7_u32)?;
//! assert_eq!(level, 7);
//!
//! let error = validate().number().name("level").max(100).validate(101_u32).unwrap_err();
//! assert_eq!(error.to_string(), "E418: Field 'level' must be at most 100");
//!
//! let unnamed = validate().string().max(3).validate("abcd").unwrap_err();
//! assert_eq!(unnamed.to_string(), "E418: string must be at most 3 characters");
//! # Ok(())
//! # }
//! ```
//!
//! `.name()` is optional and a rule with no bounds checks nothing. A bound set again replaces the earlier one:
//!
//! ```
//! use stdb_validate::validate;
//!
//! # fn main() -> stdb_error::DbResult<()> {
//! assert_eq!(validate().string().validate("any text")?, "any text");
//! assert_eq!(validate().number().min(5_u8).min(2).max(9).validate(3)?, 3);
//! assert!(validate().string().range(1..=2).max(5).validate("abcde").is_ok());
//! # Ok(())
//! # }
//! ```
//!
//! Rules that belong to one kind exist only on that kind. These do not compile:
//!
//! ```compile_fail
//! # use stdb_validate::validate;
//! validate().number::<u32>().trim();
//! ```
//!
//! ```compile_fail
//! # use stdb_validate::validate;
//! validate().string().max_items(3);
//! ```
//!
//! ```compile_fail
//! # use stdb_validate::validate;
//! validate().string().unique();
//! ```
//!
//! ```compile_fail
//! # use stdb_validate::validate;
//! validate().uuid().max_bytes(8);
//! ```
//!
//! ```compile_fail
//! # use stdb_validate::validate;
//! validate().uuid().min(1);
//! ```

mod error;
mod list;
mod number;
mod optional;
#[cfg(feature = "regex")]
mod pattern;
mod rules;
mod string;
mod uuid;

use spacetimedb::{AuthCtx, ProcedureContext, ReducerContext};
use stdb_error::{DbResult, ResultExt};

pub use error::{Name, ValidationError};
pub use list::ListRule;
pub use number::{Integer, NumberRule};
pub use optional::Optional;
#[cfg(feature = "regex")]
pub use pattern::Pattern;
pub use rules::{ItemRule, Rule};
pub use string::StringRule;
pub use uuid::UuidRule;

/// Starts a rule. It holds no state, so it is free to create.
#[derive(Debug, Clone, Copy, Default)]
pub struct Validator;

/// Starts a rule where there is no context, for pure functions and unit tests.
#[must_use]
pub fn validate() -> Validator {
    Validator
}

impl Validator {
    /// A rule for text.
    #[must_use]
    pub fn string<'a>(self) -> StringRule<'a> {
        StringRule::new()
    }

    /// A rule for an integer type, usually inferred from the bounds or the value.
    #[must_use]
    pub fn number<'a, T: Integer>(self) -> NumberRule<'a, T> {
        NumberRule::new()
    }

    /// A rule for uuids. It rejects the nil and max uuids.
    #[must_use]
    pub fn uuid<'a>(self) -> UuidRule<'a> {
        UuidRule::new()
    }

    /// A rule for a slice, from the rule its items must pass.
    #[must_use]
    pub fn list<'a, I: ItemRule>(self, item: impl FnOnce(Validator) -> I) -> ListRule<'a, I> {
        ListRule::new(item(self))
    }
}

/// Validation entry point and access checks for reducer and procedure contexts.
pub trait ValidateExt {
    /// Starts a rule.
    fn validate(&self) -> Validator;

    /// Fails with a forbidden error unless the caller is the module itself.
    fn require_internal_access(&self) -> DbResult<()>;
}

impl ValidateExt for ReducerContext {
    fn validate(&self) -> Validator {
        Validator
    }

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
    fn validate(&self) -> Validator {
        Validator
    }

    fn require_internal_access(&self) -> DbResult<()> {
        if self.sender() != self.database_identity() {
            return Err("internal access required").map_forbidden();
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetimedb::Uuid;

    fn message<T>(result: DbResult<T>) -> String {
        result.err().map(|error| error.to_string()).unwrap_or_default()
    }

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
    fn context_starts_a_rule() {
        let level = ReducerContext::__dummy()
            .validate()
            .number()
            .name("level")
            .max(5_u8)
            .validate(5);

        assert_eq!(level.unwrap(), 5);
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
    fn string_checks_length_in_characters_with_both_edges_allowed() {
        let rule = validate().string().name("name").range(2..=3);

        assert_eq!(rule.validate("ééé").unwrap(), "ééé");
        assert_eq!(
            rule.validate("é").unwrap_err().to_string(),
            "E418: Field 'name' must be at least 2"
        );
        assert_eq!(
            rule.validate("éééé").unwrap_err().to_string(),
            "E418: Field 'name' must be at most 3"
        );
    }

    #[test]
    fn string_empty_with_a_minimum_is_required() {
        assert_eq!(
            message(validate().string().name("name").min(1).validate("")),
            "E418: Field 'name' is required"
        );
        assert!(validate().string().name("name").validate("").is_ok());
    }

    #[test]
    fn string_max_bytes_caps_storage_on_top_of_characters() {
        let rule = validate().string().name("name").max(2).max_bytes(3);

        assert_eq!(
            rule.validate("éé").unwrap_err().to_string(),
            "E418: Field 'name' must be at most 3 bytes"
        );
        assert!(rule.validate("éa").is_ok());
    }

    #[test]
    fn string_trim_returns_the_trimmed_slice_and_empty_after_trim_is_required() {
        let rule = validate().string().name("name").trim().min(1);

        assert_eq!(rule.validate("  ab ").unwrap(), "ab");
        assert_eq!(message(rule.validate("   ")), "E418: Field 'name' is required");
    }

    #[test]
    fn string_no_control_rejects_control_characters_but_not_trimmed_ones() {
        let rule = validate().string().name("name").trim().no_control();

        assert_eq!(
            rule.validate("a\tb").unwrap_err().to_string(),
            "E418: Field 'name' cannot contain control characters"
        );
        assert_eq!(rule.validate("ab\n").unwrap(), "ab");
    }

    #[test]
    fn number_checks_both_edges_of_the_range() {
        let rule = validate().number().name("level").range(1..=100_u32);

        assert!(rule.validate(1).is_ok());
        assert!(rule.validate(100).is_ok());
        assert_eq!(message(rule.validate(0)), "E418: Field 'level' must be at least 1");
        assert_eq!(message(rule.validate(101)), "E418: Field 'level' must be at most 100");
    }

    #[test]
    fn rule_without_bounds_checks_nothing() {
        assert_eq!(validate().number().validate(i64::MIN).unwrap(), i64::MIN);
        assert_eq!(validate().string().validate("anything at all").unwrap(), "anything at all");
    }

    #[test]
    fn last_bound_wins() {
        let rule = validate().number().name("n").min(5_u8).min(2).max(9).range(3..=4);

        assert!(rule.validate(3).is_ok());
        assert!(rule.validate(2).is_err());
        assert!(rule.validate(5).is_err());

        let rule = validate().string().range(1..=2).max(5).min(4);

        assert!(rule.validate("abcde").is_ok());
        assert!(rule.validate("abc").is_err());
    }

    #[test]
    fn unnamed_rules_call_the_value_by_its_kind() {
        assert_eq!(
            message(validate().string().max(3).validate("abcd")),
            "E418: string must be at most 3 characters"
        );
        assert_eq!(message(validate().string().min(1).validate("")), "E418: string is required");
        assert_eq!(
            message(validate().string().min(2).validate("a")),
            "E418: string must be at least 2 characters"
        );
        assert_eq!(
            message(validate().number().min(2_u8).validate(1)),
            "E418: number must be at least 2"
        );
        assert_eq!(
            message(validate().uuid().validate(Uuid::NIL)),
            "E418: uuid must be a valid UUID"
        );
        assert_eq!(
            message(validate().list(Validator::string).max_items(1).validate(&["a", "b"])),
            "E418: list must have at most 1 items"
        );
    }

    #[test]
    fn uuid_rejects_the_sentinels_and_accepts_a_regular_uuid() {
        let rule = validate().uuid().name("id");
        let regular = Uuid::parse_str("0197f231-554c-7001-8203-040506070809").unwrap();

        assert_eq!(message(rule.validate(Uuid::NIL)), "E418: Field 'id' must be a valid UUID");
        assert!(rule.validate(Uuid::MAX).is_err());
        assert_eq!(rule.validate(regular).unwrap(), regular);
    }

    #[test]
    fn optional_passes_none_and_checks_some() {
        let rule = validate().string().name("bio").max(2).optional();

        assert_eq!(rule.validate(None).unwrap(), None);
        assert_eq!(rule.validate(Some("ab")).unwrap(), Some("ab"));
        assert_eq!(message(rule.validate(Some("abc"))), "E418: Field 'bio' must be at most 2");
    }

    #[test]
    fn list_names_items_by_position_and_counts_them() {
        let rule = validate().list(|v| v.string().min(1).max(3)).name("tags").max_items(2);
        let tags = vec!["a".to_string(), "bbbb".to_string()];

        assert_eq!(message(rule.validate(&tags)), "E418: Field 'tags[1]' must be at most 3");
        assert_eq!(rule.validate(&tags[..1]).unwrap(), &tags[..1]);
        assert_eq!(
            message(rule.validate(&["a", "b", "c"])),
            "E418: Field 'tags' must have at most 2 items"
        );
    }

    #[test]
    fn list_does_not_trim_items_so_a_padded_item_over_max_fails() {
        let rule = validate().list(|v| v.string().trim().max(2)).name("tags");

        assert_eq!(
            message(rule.validate(&["ab", "  abc "])),
            "E418: Field 'tags[1]' must be at most 2"
        );
    }

    #[test]
    fn unnamed_list_errors_keep_the_item_index() {
        let rule = validate().list(|v| v.string().max(1));

        assert_eq!(
            message(rule.validate(&["a", "bb"])),
            "E418: item[1] must be at most 1 characters"
        );
        assert_eq!(
            message(validate().list(Validator::string).unique().validate(&["a", "a"])),
            "E418: item[1] must be unique"
        );
    }

    #[test]
    fn list_unique_names_the_second_occurrence() {
        let rule = validate().list(Validator::number::<u8>).name("ids").unique();

        assert!(rule.validate(&[1, 2, 3]).is_ok());
        assert_eq!(message(rule.validate(&[1, 2, 1])), "E418: Field 'ids[2]' must be unique");
    }
}
