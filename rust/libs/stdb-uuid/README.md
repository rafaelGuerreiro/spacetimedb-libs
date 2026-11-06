# stdb-uuid

Uuid helpers for SpacetimeDB modules.

- Re-exports `spacetimedb::Uuid`.
- `UuidExt` on `ReducerContext`:
  - `try_uuid_v4()` / `try_uuid_v7()` return `DbResult<Uuid>`.
  - `uuid_v4()` / `uuid_v7()` panic on failure. A panic rolls back the reducer's transaction.

```rust
use stdb_uuid::{Uuid, UuidExt};
use stdb_error::DbResult;

fn new_ids(ctx: &ReducerContext) -> DbResult<(Uuid, Uuid)> {
    let random_id = ctx.try_uuid_v4()?;
    let sortable_id = ctx.uuid_v7();
    Ok((random_id, sortable_id))
}
```
