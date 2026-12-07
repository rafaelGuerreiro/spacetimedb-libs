# AGENTS.md

## Project overview

`spacetimedb-libs` is a set of small, plug-and-play Rust crates for SpacetimeDB 2.x modules. Each crate implements one
system, and a module adds only the crates it needs.

- `rust/` is a Cargo workspace. Every library crate lives in `rust/libs/<crate>`.
- Crates: `stdb-error`, `stdb-uuid`, `stdb-validate`, `stdb-dice`, `stdb-duration`, `stdb-signal`, `stdb-decision`,
  `stdb-match`, `stdb-inventory`, `stdb-macros` (proc-macro backend, never depended on directly) and `stdb-services`.
- `rust/tests/` holds compile-only check crates (`publish = false`) for macro expansions that exist only on wasm. The wasm
  check builds them. No runtime or integration tests go there.
- All crates share one version from `[workspace.package]` in `rust/Cargo.toml`.
- `rust/examples/` holds runnable example modules, also workspace members and never published. Each one uses the
  crates the way a module should. Keep them building and tested, and update them when a crate's API changes.

## Commands

Run all commands from `rust/`.

```bash
cargo +nightly fmt                                        # format (rustfmt.toml uses nightly options)
cargo test --workspace --all-features                     # native unit tests (all-features covers opt-in features)
cargo check --workspace --all-features --target wasm32-unknown-unknown  # the target SpacetimeDB modules build for
cargo clippy --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --exclude test-signal-route-compat
cargo package --workspace --no-verify --allow-dirty --exclude test-signal-route-compat  # packaging dry run
```

Run fmt, clippy, the tests and the wasm check after every change. Never run `cargo publish`.

## Code style

- Write idiomatic Rust and follow `rust/.rustfmt.toml` (max width 128, crate-level import granularity).
- Return `DbResult<T>` from fallible functions and reducers.
- Prefer explicit types and meaningful variable names.
- Use `#[must_use = "..."]` with a reason for validation functions. A bare `#[must_use]` on a `DbResult` trips clippy.
- Use extension traits on `ReducerContext` (for example `UuidExt`, `SignalExt`) to add behavior.
- Get randomness, time and the sender from `ReducerContext`. Modules can't use std clocks or OS randomness.
- Comments explain why, never what.

## Tables and reducers

- Table names start with `stdb_` to avoid conflicts with the app's tables.
- After the prefix come the module (the crate's system) and the table name: `stdb_<module>_<table>_v<N>`, for example
  `stdb_deferred_signal_v1`. The row struct is `Stdb<Module><Table>V<N>`, for example `StdbDeferredSignalV1`.
- Every table is private: set `private` explicitly in `#[table(...)]`. Never use `public`, and keep visibility out of the
  name.
- Set `cache_policy = required_on_disk` on persisted app tables, including scheduled tables.
  SpacetimeDB 2.17.0 requires every index on a table with this policy to be a B-tree.
  If a table has a non-B-tree index, keep the in-memory policy. Preserve index definitions in policy-only changes.
- Clients read data through views. A view is named `vw_` plus the table name (`vw_ticket_v1`), is declared `public`,
  and returns only rows the caller owns: filter by `ctx.sender()` on an indexed column. A view can also return the rows
  of the caller's group (the caller's match), found through the caller's membership, or an anonymous catalog view that
  leaves out private fields such as join codes.
- Library crates ship no view for a table that holds secrets (API tokens), only drives a scheduler, or can hold
  text the app built from data a client must not see (decision requests and results). The app writes its own view.
- Always set an explicit `name = "..."` on `#[table]`, `#[reducer]`, `#[procedure]` and `#[view]`. SpacetimeDB 2.x
  converts names by default (`foo_v1` becomes `foo_v_1`).
- Scheduled reducers and procedures also call `ctx.require_internal_access()?` from `stdb-validate`.
- On SpacetimeDB 2.17 the scheduler deletes a one-shot (`At`) reducer row after the call, and a one-shot procedure row
  before it executes. Work that must survive a failed procedure run keeps its state in a separate table (see
  `stdb-decision`'s request and attempt tables).
- An interval row (reducer or procedure) stays after a failed run and runs again one interval later. That is a valid retry pattern when the
  reducer deletes its own row on success (see `stdb-match`).

## Architecture

- One crate per system. Crates don't share a "common" crate. They depend only on the crates they use.
- Errors: `DbError` / `DbResult` come from `stdb-error`. Map errors with `ErrorMapper` / `ResultExt`
  (`map_internal_ctx`, `map_conflict_ctx`, ...) instead of formatting new errors.
- Validation logic lives in `stdb-validate`. Validate input with the builder (`ctx.validate().string().name("x")...`), and
  use `ValidationError` for failures it has no rule for, with the field name in the message.
- Cross-crate reactions go through `stdb-signal`, not direct calls between plugin crates.
- A macro that a module puts on its own item is an attribute proc-macro in `stdb-macros`, re-exported (`#[doc(inline)]`) by
  the crate that owns the runtime, like `#[stdb_signal::route]`. Each one has unit tests for its diagnostics and a
  `compile_fail` doctest.
- Use `spacetimedb` features when they exist (for example `spacetimedb::Uuid`, `ctx.new_uuid_v7()`) instead of
  writing your own.

## Testing

- Test behavior, both success and failure cases, with deterministic inputs.
- Keep tests as small unit tests inside each crate. No integration or end-to-end tests in the repo.
- Bug fixes include a regression test that fails without the fix.
- Native tests that emit signals call `stdb_signal::set_native_route(Some(route))`.

## Dependencies

- Keep external dependencies to a minimum, and ask before adding a new one.
- Prefer the standard library and `spacetimedb` features.
- Shared dependency versions go in `[workspace.dependencies]`. Crates use `<dep>.workspace = true`.
