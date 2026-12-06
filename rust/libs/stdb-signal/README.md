# stdb-signal

In-module signal bus for SpacetimeDB modules. Any crate, either the app or a plugin, defines its own signal types and
emits them. The app wires all handlers in one route function.

## Emit

```rust
use stdb_signal::{DeferredSignal, Signal, SignalExt};

#[derive(Debug)]
pub enum InventorySignal {
    ItemGranted { owner: Identity, item_id: u64 },
}
impl Signal for InventorySignal {}

#[derive(Debug, SpacetimeType)]
pub struct PruneEmptySlots { pub owner: Identity }
impl DeferredSignal for PruneEmptySlots {
    // Stored rows outlive republishes: keep the name stable, version it on breaking changes.
    const NAME: &'static str = "inventory.prune_empty_slots.v1";
}

// Runs the route now, in this transaction. A handler error is returned, so `?` rolls back.
ctx.emit(InventorySignal::ItemGranted { owner, item_id })?;

// Runs the route now. A handler error is logged, not returned.
ctx.emit_and_forget(InventorySignal::ItemGranted { owner, item_id });

// Runs the route in its own transaction after this one commits (or `defer_in(signal, delay)`).
// Dropped if this transaction rolls back.
ctx.defer(PruneEmptySlots { owner })?;
```

## Route (once, in the app crate)

```rust
use stdb_signal::Dispatch;

#[stdb_signal::route]
fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
    if let Some(signal) = dispatch.emitted::<InventorySignal>() {
        return on_inventory(ctx, signal);
    }
    if let Some(signal) = dispatch.deferred::<PruneEmptySlots>()? {
        return prune_empty_slots(ctx, signal);
    }
    // Signals nobody handles are ignored.
    Ok(())
}
```

- If no function in the module has `#[stdb_signal::route]`, the module fails to link (`undefined symbol: __stdb_signal_dispatch_v1`).
- In a deferred handler, `ctx.sender()` is the module. The original sender is on the job row
  (`Dispatch::Deferred(job)` → `job.sender`).
- Native tests: `#[stdb_signal::route]` only type-checks the function natively, so call `stdb_signal::set_native_route(Some(route))`.

## Upgrading from 0.4

`dispatcher!` was removed in 0.5.0: put `#[stdb_signal::route]` on the route function instead.

Before (0.4):

```rust
stdb_signal::dispatcher!(route);

fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> { /* ... */ }
```

After (0.5):

```rust
#[stdb_signal::route]
fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> { /* ... */ }
```

## Tables and reducers

| Name | Kind | Purpose |
|---|---|---|
| `stdb_deferred_signal_v1` | private scheduled table | pending deferred signals (BSATN payload + `NAME`). No view: it only drives the scheduler |
| `stdb_deferred_signal_run_v1` | scheduled reducer | runs the route for one job; clients can't call it |

## Not SpacetimeDB event tables

[Event tables](https://spacetimedb.com/docs/tables/event-tables) (`#[table(..., event)]`) send rows to clients for one
transaction, and have no server-side handler. Signals stay inside the module. A route can insert into an event table
when clients need to know.
