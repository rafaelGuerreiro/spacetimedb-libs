# stdb-error

Shared error type for SpacetimeDB modules.

- `DbError`: HTTP-like error variants (`BadRequest`, `Unauthorized`, `Forbidden`, `NotFound`, `Conflict`, `Validation`, `RateLimited`, `Internal`). The message is prefixed with a code, for example `E404: ...`.
- `DbResult<T>`: alias for `Result<T, DbError>`.
- `ErrorMapper` and `ResultExt`: map any `std::error::Error` into a `DbError` variant, with optional context.

```rust
use stdb_error::{DbResult, ResultExt};

fn save(ctx: &ReducerContext, row: Row) -> DbResult<Row> {
    ctx.db.row().try_insert(row).map_conflict_ctx("failed to insert row")
}
```
