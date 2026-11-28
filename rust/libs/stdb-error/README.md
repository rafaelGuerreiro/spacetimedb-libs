# stdb-error

Shared error type for SpacetimeDB modules.

- `DbError`: HTTP-like error variants (`BadRequest`, `Unauthorized`, `Forbidden`, `NotFound`, `Conflict`, `Validation`, `RateLimited`, `Internal`). The message is prefixed with a code, for example `E404: ...`.
- `DbResult<T>`: alias for `Result<T, DbError>`.
- `ErrorMapper` (`map_*_error`, `map_*_error_ctx`) maps any `Display` value into a `DbError`. `ResultExt` (`map_*`, `map_*_ctx`) does the same on a `Result`.
- `DbError::unauthorized_for(sender, reason)`: `E401` with the sender and reason in the message.

```rust
use stdb_error::{DbResult, ResultExt};

fn save(ctx: &ReducerContext, row: Row) -> DbResult<Row> {
    ctx.db.row().try_insert(row).map_conflict_ctx("failed to insert row")
}
```
