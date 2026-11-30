use crate::{
    error::Name,
    optional::Optional,
    rules::{ItemRule, Rule},
};
use stdb_error::DbResult;

#[cfg(feature = "regex")]
use crate::pattern::Pattern;

const KIND: &str = "string";

/// Rule for text. Length counts characters, not bytes. Build it with `validate().string()`.
#[derive(Debug, Clone, Copy)]
pub struct StringRule<'a> {
    name: Name<'a>,
    min: usize,
    max: usize,
    max_bytes: usize,
    trim: bool,
    no_control: bool,
    #[cfg(feature = "regex")]
    pattern: Option<&'a Pattern>,
}

impl<'a> StringRule<'a> {
    pub(crate) fn new() -> Self {
        Self {
            name: Name::Unnamed,
            min: 0,
            max: usize::MAX,
            max_bytes: usize::MAX,
            trim: false,
            no_control: false,
            #[cfg(feature = "regex")]
            pattern: None,
        }
    }

    /// Names the field in error messages.
    #[must_use]
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = Name::Field(name);
        self
    }

    /// Sets the minimum length in characters. A value above zero also makes an empty text fail as required.
    #[must_use]
    pub fn min(mut self, min: usize) -> Self {
        self.min = min;
        self
    }

    /// Sets the maximum length in characters.
    #[must_use]
    pub fn max(mut self, max: usize) -> Self {
        self.max = max;
        self
    }

    /// Sets the minimum and the maximum length in characters.
    #[must_use]
    pub fn range(mut self, range: std::ops::RangeInclusive<usize>) -> Self {
        self.min = *range.start();
        self.max = *range.end();
        self
    }

    /// Sets a maximum size in bytes, on top of the length in characters.
    #[must_use]
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// Removes leading and trailing whitespace before the other checks, and returns the trimmed text.
    #[must_use]
    pub fn trim(mut self) -> Self {
        self.trim = true;
        self
    }

    /// Rejects control characters, such as newlines and tabs.
    #[must_use]
    pub fn no_control(mut self) -> Self {
        self.no_control = true;
        self
    }

    /// Requires the text to match the pattern.
    #[cfg(feature = "regex")]
    #[must_use]
    pub fn regex(mut self, pattern: &'a Pattern) -> Self {
        self.pattern = Some(pattern);
        self
    }

    /// Makes the rule accept `None`.
    #[must_use]
    pub fn optional(self) -> Optional<Self> {
        Optional::new(self)
    }

    /// Checks the text and returns it, trimmed if the rule trims.
    #[must_use = "a validation result must be checked"]
    pub fn validate<'v>(&self, value: &'v str) -> DbResult<&'v str> {
        self.check(self.name, value, self.trim)
    }

    fn check<'v>(&self, name: Name<'_>, value: &'v str, trim: bool) -> DbResult<&'v str> {
        let value = if trim { value.trim() } else { value };
        if self.min > 0 && value.is_empty() {
            return Err(name.required(KIND));
        }

        let length = value.chars().count();
        if length < self.min {
            return Err(name.too_small(KIND, self.min, "characters"));
        }
        if length > self.max {
            return Err(name.too_large(KIND, self.max, "characters"));
        }
        if value.len() > self.max_bytes {
            return Err(name.too_large(KIND, format_args!("{} bytes", self.max_bytes), ""));
        }
        if self.no_control && value.chars().any(char::is_control) {
            return Err(name.control_characters());
        }
        #[cfg(feature = "regex")]
        if let Some(pattern) = self.pattern
            && !pattern.is_match(name, value)?
        {
            return Err(name.invalid_format());
        }
        Ok(value)
    }
}

impl<'v> Rule<&'v str> for StringRule<'_> {
    fn apply(&self, value: &'v str) -> DbResult<&'v str> {
        self.validate(value)
    }
}

impl ItemRule for StringRule<'_> {
    type Elem = str;

    fn check_item(&self, name: Name<'_>, item: &str) -> DbResult<()> {
        self.check(name, item, false).map(|_| ())
    }
}
