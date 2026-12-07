# stdb-inventory

Fungible holdings per owner for SpacetimeDB modules: award, all-or-nothing spend, atomic exchange, and one-time grants.

```toml
[dependencies]
stdb-inventory = "0.5.0"
```

The crate ships two private tables, one owner-scoped view and no reducers. Your module writes its own reducers, does its
own authorization, and calls the crate through `ctx.inventory::<Item>()`.

## Define your items

Implement `ItemKind` for your own enum. The crate stores the stable string key, never the enum value, so reordering or
adding variants never corrupts stored rows.

```rust
use stdb_inventory::ItemKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Gold,
    FreeGem,
    PaidGem,
}

impl ItemKind for Item {
    fn key(self) -> &'static str {
        match self {
            Item::Gold => "gold",
            Item::FreeGem => "gem_free",
            Item::PaidGem => "gem_paid",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        [Item::Gold, Item::FreeGem, Item::PaidGem].into_iter().find(|item| item.key() == key)
    }

    fn spend_group(self) -> &'static [Self] {
        match self {
            Item::PaidGem => &[Item::FreeGem, Item::PaidGem],
            _ => &[],
        }
    }
}
```

Paying with `PaidGem` drains `FreeGem` first. Gains always go to the kind named, so list the kind itself in its group if it can be held. Keys are 1 to 64 characters without control characters. Never reuse a key for a different item.

## Use it from a reducer

```rust
use stdb_error::{DbError, DbResult};
use stdb_inventory::InventoryExt;

#[reducer(name = "buy_chest")]
fn buy_chest(ctx: &ReducerContext) -> DbResult<()> {
    ctx.inventory::<Item>()
        .exchange(ctx.sender(), &[(Item::PaidGem, 10)], &[(Item::Gold, 500)])
}

#[reducer(name = "claim_daily")]
fn claim_daily(ctx: &ReducerContext) -> DbResult<()> {
    let day = ctx.timestamp.to_micros_since_unix_epoch() / 86_400_000_000;
    let claimed = ctx
        .inventory::<Item>()
        .grant_once(ctx.sender(), &format!("daily:{day}"), &[(Item::Gold, 50)])?;
    if !claimed {
        return Err(DbError::Conflict("daily reward already claimed".to_string()));
    }
    Ok(())
}
```

| Call | What it does |
|---|---|
| `balance(owner, kind)` | The amount held, summed over the kind's spend group. |
| `holdings(owner)` | Every kind the owner holds. A stored key the app no longer knows is skipped and logged. |
| `award(owner, gains)` | Adds every line. |
| `spend(owner, costs)` | Takes every line or nothing. |
| `exchange(owner, costs, gains)` | Takes the costs, then adds the gains, in one step. |
| `grant_once(owner, key, gains)` | Awards once per owner and key. Returns `false`, writing nothing, on a repeat. |

Every write is planned on an in-memory copy first and written only if the whole plan succeeds. Costs are applied line by
line, so duplicate kinds and groups that share a member see what earlier lines left. Gains come after all costs. A row
that reaches 0 is deleted, so a missing row means 0.

## Errors

| Case | Error |
|---|---|
| Not enough of a kind | `E409 insufficient '<kind>': have X, need Y` |
| An award past `u64::MAX` | `E409 '<kind>' would overflow: have X, adding Y` |
| A line with amount 0, or an invalid kind or grant key | `E418` |
| A write failure | `E500` |

`grant_once` returns `Ok(false)` for a repeat. Map it to a conflict if your reducer should fail.

## Tables and view

| Name | Notes |
|---|---|
| `stdb_inventory_holding_v1` (private) | One row per owner and kind, with an `owner` index. |
| `stdb_inventory_grant_v1` (private) | One row per granted key, kept forever. It is what makes a grant happen once. |
| `vw_stdb_inventory_holding_v1` (public) | The caller's own holdings, read by a point lookup on the `owner` index. |

SpacetimeDB marks only single-column constraints as unique, so each row's primary key is the owner's identity as 64 hex
characters, `:`, and the kind or grant key. The hex part has a fixed length, so two different pairs never share a key.

The grant ledger has no view. If a client needs to read it, write your own.

## Not included

Transfers between owners, slots, capacity, stack limits, non-fungible instances, reservations, a transaction history, and
signals. `exchange` is applied from the arguments you pass, so your module can log what changed itself.
