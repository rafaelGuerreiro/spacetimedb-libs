# stdb-validate

Input validation for SpacetimeDB reducers. Failures are returned as `DbError::Validation` (E418).

Start with `ctx.validate()` on a `ReducerContext` or `ProcedureContext`, or `stdb_validate::validate()` where there is no
context. Pick a kind, add rules, and call `.validate(value)`. It returns the checked value.

```rust
use stdb_error::DbResult;
use stdb_validate::{Pattern, ValidateExt};

static HANDLE: Pattern = Pattern::new(r"^[a-z0-9_]+$"); // needs the `regex` feature

fn check(ctx: &spacetimedb::ReducerContext, raw: &str, level: u32, bio: Option<&str>, tags: &[String]) -> DbResult<()> {
    let name = ctx.validate().string().name("name").trim().range(3..=20).no_control().validate(raw)?;
    let handle = ctx.validate().string().name("handle").range(3..=16).regex(&HANDLE).validate(raw)?;
    let level = ctx.validate().number().name("level").range(1..=100).validate(level)?;
    let bio = ctx.validate().string().name("bio").max(500).optional().validate(bio)?;
    let tags = ctx.validate().list(|v| v.string().max(32)).name("tags").max_items(10).unique().validate(tags)?;
    Ok(())
}
```

## Kinds

- `string()`: length counts characters. Rules: `min`, `max`, `range`, `max_bytes`, `trim`, `no_control`, `regex`.
- `number::<T>()`: any integer type, usually inferred. Rules: `min`, `max`, `range`.
- `uuid()`: rejects `Uuid::NIL` and `Uuid::MAX`.
- `list(|v| item_rule)`: rules: `max_items`, `unique`. Items are named `name[index]` in errors, or `item[index]` when the list has no name. `trim` does not apply to list items; trim them before validating.
- `.optional()` on any rule: `None` passes, `Some` is checked.

Every rule is optional. `.name("x")` sets the name used in errors; without it the message calls the value by its kind.
`min`, `max` and `range` can be called in any order and any number of times: the last call wins. A rule with no bounds
checks nothing for that bound.

Rules that belong to one kind exist only on that kind: `regex`, `trim`, `no_control` and `max_bytes` on `string()`,
`max_items` and `unique` on `list()`. Using one on another kind does not compile.

## Errors

| Case | Named | Unnamed |
| --- | --- | --- |
| Empty with `min > 0` | `Field 'x' is required` | `string is required` |
| Below minimum | `Field 'x' must be at least N` | `number must be at least N` |
| Above maximum | `Field 'x' must be at most N` | `string must be at most N characters` |
| Bad uuid | `Field 'x' must be a valid UUID` | `uuid must be a valid UUID` |
| Control characters | `Field 'x' cannot contain control characters` | `string cannot contain control characters` |
| Pattern mismatch | `Field 'x' has an invalid format` | `string has an invalid format` |
| Too many items | `Field 'x' must have at most N items` | `list must have at most N items` |
| Duplicate item | `Field 'x[i]' must be unique` | `item[i] must be unique` |

The invalid-format message never shows the pattern or the value. The error strings are built only when a check fails.

## Regex

Enable the `regex` feature (`stdb-validate = { version = "0.4", features = ["regex"] }`). A `Pattern` compiles once, on
first use. An invalid pattern fails with E500, never a panic. Call `Pattern::check()` on each static in a unit test so a
broken pattern fails in CI.

## Access checks

`ctx.require_internal_access()`: only internal callers (scheduled reducers and procedures) may call. On `ReducerContext`
it uses `ctx.sender_auth().is_internal()`. `ProcedureContext` has no `sender_auth` in SpacetimeDB 2.14, so it compares
sender with the database identity. Both fail with E403 (`DbError::Forbidden`).

## Upgrading from 0.3

The free functions `validate_str`, `validate_uuid` and `validate_u8` … `validate_isize` are removed. `validate_str`
counted bytes; the string rule counts characters, so add `.max_bytes(n)` to keep a byte cap.
