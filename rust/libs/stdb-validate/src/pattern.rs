use crate::error::Name;
use regex::Regex;
use std::sync::OnceLock;
use stdb_error::{DbError, DbResult};

/// A regular expression that compiles once, on first use. Declare it as a `static`.
///
/// ```
/// use stdb_validate::Pattern;
///
/// static HANDLE: Pattern = Pattern::new(r"^[a-z0-9_]+$");
///
/// assert!(HANDLE.check().is_ok());
/// ```
///
/// A rule that is not a string has no `regex` method:
///
/// ```compile_fail
/// use stdb_validate::{validate, Pattern};
///
/// static HANDLE: Pattern = Pattern::new("^a$");
/// let _ = validate().number::<u8>().regex(&HANDLE);
/// ```
#[derive(Debug)]
pub struct Pattern {
    source: &'static str,
    compiled: OnceLock<Result<Regex, regex::Error>>,
}

impl Pattern {
    /// Stores the pattern. It is compiled on first use.
    #[must_use]
    pub const fn new(source: &'static str) -> Self {
        Self {
            source,
            compiled: OnceLock::new(),
        }
    }

    /// Compiles the pattern and fails with E500 if it is invalid. Call it from a unit test on every static pattern.
    pub fn check(&self) -> DbResult<()> {
        self.regex()
            .map(|_| ())
            .map_err(|error| DbError::internal(format!("invalid validation pattern: {error}")))
    }

    pub(crate) fn is_match(&self, name: Name<'_>, value: &str) -> DbResult<bool> {
        let regex = self.regex().map_err(|_| name.invalid_pattern())?;
        Ok(regex.is_match(value))
    }

    fn regex(&self) -> Result<&Regex, &regex::Error> {
        self.compiled.get_or_init(|| Regex::new(self.source)).as_ref()
    }
}

#[cfg(test)]
mod tests {
    use crate::validate;

    use super::*;

    static HANDLE: Pattern = Pattern::new(r"^[a-z0-9_]+$");
    static BROKEN: Pattern = Pattern::new("(");

    #[test]
    fn regex_accepts_a_match_and_rejects_the_rest_without_echoing_pattern_or_value() {
        let rule = validate().string().name("handle").regex(&HANDLE);

        assert_eq!(rule.validate("ada_1").unwrap(), "ada_1");
        let message = rule.validate("Secret!").unwrap_err().to_string();
        assert_eq!(message, "E418: Field 'handle' has an invalid format");
    }

    #[test]
    fn invalid_pattern_is_e500_for_the_rule_and_for_check() {
        let message = validate()
            .string()
            .name("handle")
            .regex(&BROKEN)
            .validate("a")
            .unwrap_err()
            .to_string();

        assert_eq!(message, "E500: invalid validation pattern for field 'handle'");
        assert_eq!(
            validate().string().regex(&BROKEN).validate("a").unwrap_err().to_string(),
            "E500: invalid validation pattern for string"
        );
        let list = validate().list(|v| v.string().regex(&BROKEN));
        assert_eq!(
            list.validate(&["a"]).unwrap_err().to_string(),
            "E500: invalid validation pattern for item[0]"
        );
        assert!(
            BROKEN
                .check()
                .unwrap_err()
                .to_string()
                .starts_with("E500: invalid validation pattern")
        );
        assert!(HANDLE.check().is_ok());
    }
}
