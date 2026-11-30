use crate::{
    error::Name,
    optional::Optional,
    rules::{ItemRule, Rule},
};
use spacetimedb::Uuid;
use stdb_error::DbResult;

/// Rule for uuids. It rejects the nil and max uuids. Build it with `validate().uuid()`.
#[derive(Debug, Clone, Copy)]
pub struct UuidRule<'a> {
    name: Name<'a>,
}

impl<'a> UuidRule<'a> {
    pub(crate) fn new() -> Self {
        Self { name: Name::Unnamed }
    }

    /// Names the field in error messages.
    #[must_use]
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = Name::Field(name);
        self
    }

    /// Makes the rule accept `None`.
    #[must_use]
    pub fn optional(self) -> Optional<Self> {
        Optional::new(self)
    }

    /// Checks the uuid and returns it.
    #[must_use = "a validation result must be checked"]
    pub fn validate(&self, value: Uuid) -> DbResult<Uuid> {
        check(self.name, value)
    }
}

fn check(name: Name<'_>, value: Uuid) -> DbResult<Uuid> {
    if value == Uuid::NIL || value == Uuid::MAX {
        return Err(name.invalid_uuid());
    }
    Ok(value)
}

impl Rule<Uuid> for UuidRule<'_> {
    fn apply(&self, value: Uuid) -> DbResult<Uuid> {
        self.validate(value)
    }
}

impl ItemRule for UuidRule<'_> {
    type Elem = Uuid;

    fn check_item(&self, name: Name<'_>, item: &Uuid) -> DbResult<()> {
        check(name, *item).map(|_| ())
    }
}
