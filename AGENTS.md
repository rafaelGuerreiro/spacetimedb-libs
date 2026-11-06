# AGENTS.md

## Project overview

`spacetimedb-libs` is a set of small, plug-and-play Rust crates for SpacetimeDB 2.x modules. Each crate implements one
system, and a module adds only the crates it needs.

- `rust/` is a Cargo workspace. Every crate lives in `rust/libs/<crate>`.
- Crates: `stdb-error`, `stdb-uuid`, `stdb-validate`, `stdb-dice`, `stdb-duration`, `stdb-signal`. `stdb-match` and
  `stdb-inventory` are placeholders.
- All crates share one version from `[workspace.package]` in `rust/Cargo.toml`.
- `python/` is a uv workspace with `stdb-module` (backend wasm bindings) and `stdb-sdk` (client). Run `uv sync`,
  `uv run ruff format`, `uv run ruff check`, `uv run mypy stdb-module stdb-sdk` and `uv run pytest` from `python/`.
  The wasm runtime is a separate Rust crate in `python/stdb-module/runtime` (own lockfile, not in `rust/`). Run
  `cargo +nightly fmt -- --config-path ../../../rust`, `cargo test`, `cargo clippy --all-targets` and
  `cargo check --target wasm32-unknown-unknown` there.

## Commands

Run all commands from `rust/`.

```bash
cargo +nightly fmt                                        # format (rustfmt.toml uses nightly options)
cargo test --workspace                                    # native unit tests
cargo check --workspace --target wasm32-unknown-unknown   # the target SpacetimeDB modules build for
cargo clippy --workspace --all-targets
cargo package --workspace --no-verify --allow-dirty       # packaging dry run
```

Run fmt, the tests and the wasm check after every change. Never run `cargo publish`.

## Code style

- Write idiomatic Rust and follow `rust/.rustfmt.toml` (max width 128, crate-level import granularity).
- Return `DbResult<T>` from fallible functions and reducers.
- Prefer explicit types and meaningful variable names.
- Use `#[must_use]` for validation functions.
- Use extension traits on `ReducerContext` (for example `UuidExt`, `SignalExt`) to add behavior.
- Get randomness, time and the sender from `ReducerContext`. Modules can't use std clocks or OS randomness.
- Comments explain why, never what.

## Tables and reducers

- Table names start with `stdb_` to avoid conflicts with the app's tables.
- After the prefix comes the visibility scope: `pub` (everyone can see), `own` (only owners can see), `priv` (only
  the server can see).
- Names end with a version number, for example `stdb_priv_deferred_signal_v1`.
- Always set an explicit `name = "..."` on `#[table]` and `#[reducer]`. SpacetimeDB 2.x converts names by default
  (`foo_v1` becomes `foo_v_1`).
- Scheduled reducers also call `ctx.require_private_access()?` from `stdb-validate`.

## Architecture

- One crate per system. Crates don't share a "common" crate. They depend only on the crates they use.
- Errors: `DbError` / `DbResult` come from `stdb-error`. Map errors with `ErrorMapper` / `ResultExt`
  (`map_internal_ctx`, `map_conflict_ctx`, ...) instead of formatting new errors.
- Validation logic lives in `stdb-validate`. Use `ValidationError` for input validation failures, and put the field
  name in the message.
- Cross-crate reactions go through `stdb-signal`, not direct calls between plugin crates.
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
