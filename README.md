# spacetimedb-libs

A collection of built-in functionalities and integrations designed to accelerate game development with SpacetimeDB. This repository provides both server-side libraries and client-side integrations to help developers quickly add backend capabilities to their games.

## Project Structure

### `/rust`
Contains Rust libraries that provide common backend functionalities for SpacetimeDB-based games:

- **`stdb-error`**: Shared `DbError` / `DbResult` types and error mapping helpers
- **`stdb-uuid`**: Uuid generation (`try_uuid_v4`, `uuid_v7`, ...)
- **`stdb-validate`**: Input validation builder for strings, numbers, uuids and lists
- **`stdb-dice`**: Dice rolls on the reducer RNG
- **`stdb-duration`**: `Duration` and `Timestamp` helpers
- **`stdb-signal`**: In-module signal bus: sync handlers in the same transaction, deferred handlers in their own
- **`stdb-services`**: The `impl_services!` macro for per-domain service structs over `ReducerContext` (its proc-macro backend, `stdb-services-macros`, is re-exported)
- **`stdb-decision`**: Jev and OpenAI Decisions API client: call it from a procedure, or queue requests from a reducer

Each crate is independent. Add only the ones your module needs.

Runnable example modules live in [`/rust/examples`](rust/examples/README.md).

## Getting Started

```toml
[dependencies]
stdb-error = "0.4.0"
stdb-uuid = "0.4.0"
stdb-validate = "0.4.0"
```

```rust
use spacetimedb::ReducerContext;
use stdb_uuid::UuidExt;
use stdb_error::DbResult;
use stdb_validate::ValidateExt;

fn create(ctx: &ReducerContext, display_name: String) -> DbResult<()> {
    let display_name = ctx.validate().string().name("display_name").trim().range(3..=20).validate(&display_name)?;
    let id = ctx.try_uuid_v7()?;
    // ...
    Ok(())
}
```

## Publishing

Add the crates you need from crates.io:

```bash
cargo add stdb-error stdb-uuid stdb-validate
```

All crates share one version and are released together. While the version is `0.x`, a minor bump may break the API, so
depend on a matching minor (`"0.4"`) across crates. `stdb-inventory` and `stdb-match` have no real code yet and are
excluded from the 0.4.0 release (`publish = false`).

Publish order, so that each crate finds its dependencies on crates.io:

1. `stdb-error`
2. `stdb-validate`, `stdb-uuid`, `stdb-dice`, `stdb-duration`, `stdb-services-macros`
3. `stdb-services`, `stdb-signal`
4. `stdb-decision`

## Development

This project uses Rust with Cargo workspaces. To build all libraries:

```bash
cd rust
cargo +nightly fmt && cargo check --all && cargo build
```

To run tests:

```bash
cd rust
cargo +nightly fmt && cargo check --all && cargo test
```

## Contributing

Contributions are welcome! Please feel free to submit issues and pull requests.

## License

This project is licensed under the terms of the MIT license. See the LICENSE file for details.
