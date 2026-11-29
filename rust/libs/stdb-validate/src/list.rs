use crate::{
    error::Name,
    optional::Optional,
    rules::{ItemRule, Rule},
};
use std::borrow::Borrow;
use stdb_error::DbResult;

/// Rule for slices. Every item must pass the item rule. Build it with `validate().list(|v| v.string())`.
///
/// Items are checked as given. A `trim` on the item rule changes what is checked, not what the slice holds.
#[derive(Debug, Clone, Copy)]
pub struct ListRule<'a, I> {
    name: Name<'a>,
    item: I,
    max_items: usize,
    unique: bool,
}

impl<'a, I: ItemRule> ListRule<'a, I> {
    pub(crate) fn new(item: I) -> Self {
        Self {
            name: Name::Unnamed,
            item,
            max_items: usize::MAX,
            unique: false,
        }
    }

    /// Names the field in error messages. Items are named `name[index]`.
    #[must_use]
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = Name::Field(name);
        self
    }

    /// Sets the maximum number of items.
    #[must_use]
    pub fn max_items(mut self, max_items: usize) -> Self {
        self.max_items = max_items;
        self
    }

    /// Rejects equal items.
    #[must_use]
    pub fn unique(mut self) -> Self {
        self.unique = true;
        self
    }

    /// Makes the rule accept `None`.
    #[must_use]
    pub fn optional(self) -> Optional<Self> {
        Optional::new(self)
    }

    /// Checks the count, every item and, if asked, the uniqueness. Returns the slice.
    #[must_use = "a validation result must be checked"]
    pub fn validate<'v, S: Borrow<I::Elem>>(&self, items: &'v [S]) -> DbResult<&'v [S]> {
        if items.len() > self.max_items {
            return Err(self.name.too_many_items(self.max_items));
        }

        for (index, item) in items.iter().enumerate() {
            let item: &I::Elem = item.borrow();
            self.item.check_item(self.item_name(index), item)?;
            if self.unique && items[..index].iter().any(|earlier| earlier.borrow() == item) {
                return Err(self.item_name(index).duplicated("list item"));
            }
        }
        Ok(items)
    }

    fn item_name(&self, index: usize) -> Name<'a> {
        match self.name {
            Name::Field(name) | Name::Item(name, _) => Name::Item(name, index),
            Name::Unnamed => Name::Unnamed,
        }
    }
}

impl<'v, S: Borrow<I::Elem>, I: ItemRule> Rule<&'v [S]> for ListRule<'_, I> {
    fn apply(&self, items: &'v [S]) -> DbResult<&'v [S]> {
        self.validate(items)
    }
}
