use crate::error::Name;
use stdb_error::DbResult;

/// A rule that checks one value of type `V` and returns it, trimmed if the rule trims.
pub trait Rule<V> {
    /// Checks the value and returns it.
    fn apply(&self, value: V) -> DbResult<V>;
}

/// A rule that can check the items of a list.
pub trait ItemRule {
    /// The item type, as `str` for strings.
    type Elem: ?Sized + PartialEq;

    /// Checks one item. `name` says how errors call it.
    fn check_item(&self, name: Name<'_>, item: &Self::Elem) -> DbResult<()>;
}
