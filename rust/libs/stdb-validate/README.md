# stdb-validate

Input validation helpers for SpacetimeDB reducers. Failures are returned as `DbError::Validation`.

- `validate_str(name, value, min_length, max_length)`
- `validate_u8` … `validate_u128`, `validate_usize`, `validate_i8` … `validate_i128`, `validate_isize`: `(name, value, min_value, max_value)`
- `validate_uuid(name, uuid)`: rejects `Uuid::NIL` and `Uuid::MAX`
- `ValidateExt::require_private_access()` on `ReducerContext`: only the database identity (the module itself, e.g. scheduled reducers) may call. Fails with `DbError::Unauthorized`.

```rust
use stdb_error::DbResult;
use stdb_validate::{validate_str, validate_u32};

fn check(name: &str, level: u32) -> DbResult<()> {
    validate_str("name", name, 3, 20)?;
    validate_u32("level", level, 1, 100)?;
    Ok(())
}
```
