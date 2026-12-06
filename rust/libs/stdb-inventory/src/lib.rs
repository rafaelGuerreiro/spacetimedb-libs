//! Fungible holdings per owner for SpacetimeDB modules: award, all-or-nothing spend, atomic exchange and one-time grants.
//!
//! The app describes its items by implementing [`ItemKind`], writes its own reducers, does its own authorization, and
//! calls [`InventoryExt::inventory`] on the `ReducerContext`. Every write is planned on an in-memory copy of the
//! holdings first, so a failed spend or exchange is rejected before any row changes. A write that fails midway can
//! still have changed rows, so nothing is kept only when the caller propagates the error and the transaction rolls
//! back; see [`Inventory`].
//!
//! ```ignore
//! #[derive(Clone, Copy, PartialEq, Eq, Debug)]
//! enum Item { Gold, FreeGem, PaidGem }
//!
//! impl ItemKind for Item {
//!     fn key(self) -> &'static str { /* "gold", "gem_free", "gem_paid" */ }
//!     fn from_key(key: &str) -> Option<Self> { /* the inverse */ }
//!     fn spend_group(self) -> &'static [Self] {
//!         match self {
//!             Item::PaidGem => &[Item::FreeGem, Item::PaidGem],
//!             _ => &[],
//!         }
//!     }
//! }
//!
//! ctx.inventory::<Item>().exchange(owner, &[(Item::PaidGem, 10)], &[(Item::Gold, 500)])?;
//! ```

mod key;
mod plan;
mod store;

use spacetimedb::{Identity, ReducerContext, Table, log};
use stdb_error::{DbResult, ResultExt};

pub use store::{
    StdbInventoryGrantV1, StdbInventoryHoldingV1, stdb_inventory_grant_v1, stdb_inventory_holding_v1,
    vw_stdb_inventory_holding_v1,
};

/// An app's item type. The crate stores the stable [`key`](ItemKind::key), never the Rust value, so reordering or
/// adding kinds never corrupts stored rows.
pub trait ItemKind: Copy + Eq + std::fmt::Debug + 'static {
    /// Stable stored key, 1 to 64 characters without control characters. Never reuse one for a different item.
    fn key(self) -> &'static str;

    /// The kind stored under `key`, or `None` for a key the app retired.
    fn from_key(key: &str) -> Option<Self>;

    /// Ordered kinds that pay for this one, for example a free and a paid variant of one currency. Empty means only
    /// itself. Spending drains the group in order, and [`Inventory::balance`] sums it. Gains always go to the kind
    /// named, so list the kind itself in its group if it can be held.
    fn spend_group(self) -> &'static [Self] {
        &[]
    }
}

/// Holdings access on the reducer context.
pub trait InventoryExt {
    /// Holdings of the item type `K`.
    fn inventory<K: ItemKind>(&self) -> Inventory<'_, K>;
}

impl InventoryExt for ReducerContext {
    fn inventory<K: ItemKind>(&self) -> Inventory<'_, K> {
        Inventory {
            ctx: self,
            kinds: std::marker::PhantomData,
        }
    }
}

fn known_holdings<K: ItemKind>(rows: impl Iterator<Item = (String, u64)>) -> (Vec<(K, u64)>, Vec<String>) {
    let mut known = Vec::new();
    let mut unknown = Vec::new();
    for (key, amount) in rows {
        match K::from_key(&key) {
            Some(kind) => known.push((kind, amount)),
            None => unknown.push(key),
        }
    }
    (known, unknown)
}

/// Reads and writes holdings in the caller's transaction.
///
/// A write can fail after it changed some rows. Callers must propagate the returned error so the transaction rolls
/// back, and must not swallow it.
pub struct Inventory<'a, K> {
    ctx: &'a ReducerContext,
    kinds: std::marker::PhantomData<K>,
}

impl<K: ItemKind> Inventory<'_, K> {
    /// What the owner holds of `kind`, summed over its spend group. Saturates at `u64::MAX`.
    pub fn balance(&self, owner: Identity, kind: K) -> DbResult<u64> {
        plan::validate_kind(kind)?;
        let group = plan::touched(&[(kind, 1)], &[]);
        let total: u128 = self
            .read_amounts(owner, &group)
            .iter()
            .map(|&(_, amount)| u128::from(amount))
            .sum();
        Ok(u64::try_from(total).unwrap_or(u64::MAX))
    }

    /// Everything the owner holds. A stored key the app no longer knows is skipped and logged as a warning.
    pub fn holdings(&self, owner: Identity) -> DbResult<Vec<(K, u64)>> {
        let rows = self.ctx.db.stdb_inventory_holding_v1().owner().filter(owner);
        let (known, unknown) = known_holdings(rows.map(|row| (row.kind, row.amount)));
        for key in unknown {
            log::warn!("skipping unknown item kind '{key}' held by {owner}");
        }
        Ok(known)
    }

    /// Adds every line. A line that would pass `u64::MAX` fails with a conflict and nothing is written.
    pub fn award(&self, owner: Identity, gains: &[(K, u64)]) -> DbResult<()> {
        self.exchange(owner, &[], gains)
    }

    /// Takes every line or nothing. Not holding enough fails with a conflict that names the kind.
    pub fn spend(&self, owner: Identity, costs: &[(K, u64)]) -> DbResult<()> {
        self.exchange(owner, costs, &[])
    }

    /// Takes the costs line by line and then adds the gains, in one step. A kind that is both a cost and a gain nets out.
    /// The app decides prices and contents, and can log what changed from its own arguments.
    pub fn exchange(&self, owner: Identity, costs: &[(K, u64)], gains: &[(K, u64)]) -> DbResult<()> {
        plan::validate_lines(costs)?;
        plan::validate_lines(gains)?;
        let kinds = plan::touched(costs, gains);
        let current = self.read_amounts(owner, &kinds);
        let changes = plan::plan(&current, costs, gains)?;
        self.write(owner, &changes)
    }

    /// Applies the gains once per owner and grant key, for example `daily:2026-12-06`. The key and gains are validated
    /// first, so a malformed call fails even when the grant already happened. Returns `false`, writing nothing, when
    /// it did. Map that to a conflict if your reducer should fail.
    pub fn grant_once(&self, owner: Identity, grant_key: &str, gains: &[(K, u64)]) -> DbResult<bool> {
        key::validate_key("grant_key", grant_key)?;
        plan::validate_lines(gains)?;
        let ledger_key = key::encode(owner, grant_key);
        if self.ctx.db.stdb_inventory_grant_v1().grant_key().find(&ledger_key).is_some() {
            return Ok(false);
        }

        self.award(owner, gains)?;
        self.ctx
            .db
            .stdb_inventory_grant_v1()
            .try_insert(StdbInventoryGrantV1 {
                grant_key: ledger_key,
                owner,
                key: grant_key.to_string(),
                granted_at: self.ctx.timestamp,
            })
            .map_internal_ctx(format!("failed to record grant '{grant_key}'"))?;
        Ok(true)
    }

    fn read_amounts(&self, owner: Identity, kinds: &[K]) -> Vec<(K, u64)> {
        kinds
            .iter()
            .filter_map(|&kind| {
                let row = self
                    .ctx
                    .db
                    .stdb_inventory_holding_v1()
                    .holding_key()
                    .find(key::encode(owner, kind.key()))?;
                Some((kind, row.amount))
            })
            .collect()
    }

    fn write(&self, owner: Identity, changes: &[(K, u64)]) -> DbResult<()> {
        let table = self.ctx.db.stdb_inventory_holding_v1();
        for &(kind, amount) in changes {
            let holding_key = key::encode(owner, kind.key());
            if amount == 0 {
                table.holding_key().delete(&holding_key);
                continue;
            }

            table
                .holding_key()
                .try_insert_or_update(StdbInventoryHoldingV1 {
                    holding_key,
                    owner,
                    kind: kind.key().to_string(),
                    amount,
                    updated_at: self.ctx.timestamp,
                })
                .map_internal_ctx(format!("failed to save '{}'", kind.key()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Gold;

    impl ItemKind for Gold {
        fn key(self) -> &'static str {
            "gold"
        }

        fn from_key(key: &str) -> Option<Self> {
            (key == "gold").then_some(Gold)
        }
    }

    #[test]
    fn an_unknown_stored_key_is_skipped() {
        let rows = vec![("retired".to_string(), 3), ("gold".to_string(), 5)];
        let (known, unknown) = known_holdings::<Gold>(rows.into_iter());
        assert_eq!(known, vec![(Gold, 5)]);
        assert_eq!(unknown, vec!["retired".to_string()]);
    }
}
