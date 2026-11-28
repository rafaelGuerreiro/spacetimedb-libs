# stdb-validate

Input validation helpers for SpacetimeDB reducers. Failures are returned as `DbError::Validation`.

- `validate_str(name, value, min_length, max_length)`
- `validate_u8` … `validate_u128`, `validate_usize`, `validate_i8` … `validate_i128`, `validate_isize`: `(name, value, min_value, max_value)`
- `validate_uuid(name, uuid)`: rejects `Uuid::NIL` and `Uuid::MAX`
- `ValidateExt::require_internal_access()`: only internal callers (scheduled reducers and procedures) may call. On `ReducerContext` it uses `ctx.sender_auth().is_internal()` and fails with E403 (`DbError::Forbidden`). `ProcedureContext` has no `sender_auth` in SpacetimeDB 2.14, so it compares sender with the database identity and fails with E401 (`DbError::Unauthorized`).

```rust
use stdb_error::DbResult;
use stdb_validate::{validate_str, validate_u32};

fn check(name: &str, level: u32) -> DbResult<()> {
    validate_str("name", name, 3, 20)?;
    validate_u32("level", level, 1, 100)?;
    Ok(())
}
```
