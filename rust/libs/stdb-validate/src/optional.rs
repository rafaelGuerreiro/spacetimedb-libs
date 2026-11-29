use crate::rules::Rule;
use stdb_error::DbResult;

/// A rule that lets `None` pass and checks the value of `Some`. Build it with `.optional()` on any rule.
#[derive(Debug, Clone, Copy)]
pub struct Optional<R> {
    rule: R,
}

impl<R> Optional<R> {
    pub(crate) fn new(rule: R) -> Self {
        Self { rule }
    }

    /// Passes `None` as is and checks the value of `Some`.
    #[must_use = "a validation result must be checked"]
    pub fn validate<V>(&self, value: Option<V>) -> DbResult<Option<V>>
    where
        R: Rule<V>,
    {
        value.map(|value| self.rule.apply(value)).transpose()
    }
}
