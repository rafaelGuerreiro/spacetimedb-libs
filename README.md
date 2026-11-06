# spacetimedb-libs

A collection of built-in functionalities and integrations designed to accelerate game development with SpacetimeDB. This repository provides both server-side libraries and client-side integrations to help developers quickly add backend capabilities to their games.

## Project Structure

### `/rust`
Contains Rust libraries that provide common backend functionalities for SpacetimeDB-based games:

- **`stdb-error`**: Shared `DbError` / `DbResult` types and error mapping helpers
- **`stdb-uuid`**: Uuid generation (`try_uuid_v4`, `uuid_v7`, ...)
- **`stdb-validate`**: Input validation for strings, numbers and uuids
- **`stdb-dice`**: Dice rolls on the reducer RNG
- **`stdb-duration`**: `Duration` and `Timestamp` helpers
- **`stdb-signal`**: In-module signal bus: sync handlers in the same transaction, deferred handlers in their own

Each crate is independent. Add only the ones your module needs.

### `/python`
A [uv](https://docs.astral.sh/uv/) workspace with the Python projects. Both are early scaffolds, see [python/README.md](python/README.md):

- **`stdb-module`**: Backend. Write a SpacetimeDB module in Python (wasm ABI bindings)
- **`stdb-sdk`**: Frontend. Python client SDK for SpacetimeDB

## Getting Started

```toml
[dependencies]
stdb-error = "0.2.0"
stdb-uuid = "0.2.0"
stdb-validate = "0.2.0"
```

```rust
use spacetimedb::ReducerContext;
use stdb_uuid::UuidExt;
use stdb_error::DbResult;
use stdb_validate::validate_str;

fn create(ctx: &ReducerContext, display_name: String) -> DbResult<()> {
    validate_str("display_name", &display_name, 3, 20)?;
    let id = ctx.try_uuid_v7()?;
    // ...
    Ok(())
}
```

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
