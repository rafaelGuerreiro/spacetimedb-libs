use crate::{
    error::Name,
    optional::Optional,
    rules::{ItemRule, Rule},
};
use std::{fmt::Display, ops::RangeInclusive};
use stdb_error::DbResult;

const KIND: &str = "number";

/// The integer types a number rule accepts.
pub trait Integer: Copy + PartialOrd + Display {
    /// The smallest value of the type.
    const MIN: Self;
    /// The largest value of the type.
    const MAX: Self;
}

macro_rules! impl_integer {
    ($($type:ty),*) => {
        $(impl Integer for $type {
            const MIN: Self = <$type>::MIN;
            const MAX: Self = <$type>::MAX;
        })*
    };
}

impl_integer!(u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize);

/// Rule for integers. Build it with `validate().number::<T>()`.
#[derive(Debug, Clone, Copy)]
pub struct NumberRule<'a, T> {
    name: Name<'a>,
    min: T,
    max: T,
}

impl<'a, T: Integer> NumberRule<'a, T> {
    pub(crate) fn new() -> Self {
        Self {
            name: Name::Unnamed,
            min: T::MIN,
            max: T::MAX,
        }
    }

    /// Names the field in error messages.
    #[must_use]
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = Name::Field(name);
        self
    }

    /// Sets the minimum value.
    #[must_use]
    pub fn min(mut self, min: T) -> Self {
        self.min = min;
        self
    }

    /// Sets the maximum value.
    #[must_use]
    pub fn max(mut self, max: T) -> Self {
        self.max = max;
        self
    }

    /// Sets the minimum and the maximum value, both inclusive.
    #[must_use]
    pub fn range(mut self, range: RangeInclusive<T>) -> Self {
        self.min = *range.start();
        self.max = *range.end();
        self
    }

    /// Makes the rule accept `None`.
    #[must_use]
    pub fn optional(self) -> Optional<Self> {
        Optional::new(self)
    }

    /// Checks the value and returns it.
    #[must_use = "a validation result must be checked"]
    pub fn validate(&self, value: T) -> DbResult<T> {
        self.check(self.name, value)
    }

    fn check(&self, name: Name<'_>, value: T) -> DbResult<T> {
        if value < self.min {
            return Err(name.too_small(KIND, self.min, ""));
        }
        if value > self.max {
            return Err(name.too_large(KIND, self.max, ""));
        }
        Ok(value)
    }
}

impl<T: Integer> Rule<T> for NumberRule<'_, T> {
    fn apply(&self, value: T) -> DbResult<T> {
        self.validate(value)
    }
}

impl<T: Integer> ItemRule for NumberRule<'_, T> {
    type Elem = T;

    fn check_item(&self, name: Name<'_>, item: &T) -> DbResult<()> {
        self.check(name, *item).map(|_| ())
    }
}
