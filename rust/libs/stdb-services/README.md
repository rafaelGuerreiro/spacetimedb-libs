# stdb-services

The `impl_services!` macro for SpacetimeDB modules. It generates the per-domain services boilerplate: a services struct
holding a `&ReducerContext`, a link trait, and its impl on `ReducerContext`. The struct derefs to `ReducerContext`, so
service methods can use `self.db`, `self.timestamp` and `self.sender()` directly.

```rust
stdb_services::impl_services!(BillingServices, BillingServicesExt, billing);

impl BillingServices<'_> {
    pub fn charge(&self, amount: u64) -> DbResult<()> {
        // self.db, self.timestamp, ...
        Ok(())
    }
}

#[reducer]
fn charge(ctx: &ReducerContext, amount: u64) -> DbResult<()> {
    ctx.billing().charge(amount)
}
```

The macro refers to `spacetimedb` through `$crate`, so the calling module needs no extra import for it.
