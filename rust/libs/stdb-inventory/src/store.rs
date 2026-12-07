#![expect(
    unused_qualifications,
    missing_docs,
    reason = "the table and view macros generate undocumented items with fully qualified paths that the lints blame on the attribute"
)]

use spacetimedb::{Identity, Timestamp, ViewContext, table, view};

/// One counter per owner and kind. A row is deleted when its amount reaches 0, so a missing row means 0.
#[table(accessor = stdb_inventory_holding_v1, name = "stdb_inventory_holding_v1", private, cache_policy = required_on_disk)]
#[derive(Debug, Clone)]
pub struct StdbInventoryHoldingV1 {
    /// The owner's identity as 64 hex characters, `:` and the kind key. Gives one row per owner and kind.
    #[primary_key]
    pub holding_key: String,
    /// Who holds the amount.
    #[index(btree)]
    pub owner: Identity,
    /// The app's stable key of the item kind.
    pub kind: String,
    /// How many the owner holds, always above 0.
    pub amount: u64,
    /// When the amount last changed.
    pub updated_at: Timestamp,
}

/// A one-time grant that already happened. Rows are kept forever: they are what makes a grant happen once.
#[table(accessor = stdb_inventory_grant_v1, name = "stdb_inventory_grant_v1", private, cache_policy = required_on_disk)]
#[derive(Debug, Clone)]
pub struct StdbInventoryGrantV1 {
    /// The owner's identity as 64 hex characters, `:` and the grant key.
    #[primary_key]
    pub grant_key: String,
    /// Who received the grant.
    #[index(btree)]
    pub owner: Identity,
    /// The app's key for the grant, for example `daily:2026-12-06`.
    pub key: String,
    /// When the grant was applied.
    pub granted_at: Timestamp,
}

/// The caller's own holdings. A point read on the owner index, so a write to another owner's row never re-runs it.
#[view(accessor = vw_stdb_inventory_holding_v1, name = "vw_stdb_inventory_holding_v1", public)]
pub fn vw_stdb_inventory_holding_v1(ctx: &ViewContext) -> Vec<StdbInventoryHoldingV1> {
    ctx.db.stdb_inventory_holding_v1().owner().filter(ctx.sender()).collect()
}
