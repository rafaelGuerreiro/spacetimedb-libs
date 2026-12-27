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
- **`stdb-services`**: The `impl_services!` macro for per-domain service structs over `ReducerContext` (its proc-macro backend, `stdb-macros`, is re-exported)
- **stdb-telemetry**: Persist typed reducer metrics with reusable user property snapshots.
- **`stdb-firebase-analytics`**: Map telemetry to Firebase app events and deliver them through GA4 Measurement Protocol.
- **`stdb-decision`**: Jev and OpenAI Decisions API client: call it from a procedure, or queue requests from a reducer
- **`stdb-inventory`**: Fungible holdings per owner: award, all-or-nothing spend, atomic exchange, and one-time grants
- **`stdb-match`**: Lobbies, a FIFO queue, match lifecycle, turn deadlines, and reconnect grace. Match events run through `stdb-signal`.

Each crate is independent. Add only the ones your module needs.

Runnable example modules live in [`/rust/examples`](rust/examples/README.md).

## Getting Started

```toml
[dependencies]
stdb-error = "0.5.0"
stdb-uuid = "0.5.0"
stdb-validate = "0.5.0"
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
depend on a matching minor (`"0.5"`) across crates.

The release workflow publishes the crates in dependency order (`cargo publish --workspace` handles the ordering).

## Releasing

Owner setup, once, in this order:

1. Create the `release` environment in the repository settings. Make the owner a required reviewer and restrict
   deployment branches and tags to `v*.*.*` tags. Do this first: GitHub creates a referenced environment without any
   protection if it does not exist.
2. For each crate on crates.io, add a trusted publisher: this repository, workflow `release.yml`, environment
   `release`.
3. A crate that is not on crates.io yet needs one manual publish first, then its trusted publisher, before the tag.

To release:

1. Bump the workspace version in `rust/Cargo.toml` (`[workspace.package]` and the `version` of each path dependency in
   `[workspace.dependencies]`) and merge it to `master`.
2. Tag the merge commit `vX.Y.Z`, matching that version, and push the tag. Tags must have the `v` prefix.
3. The `Release` workflow checks the tag against the version, runs the CI gate, then publishes the crates to crates.io
   after a reviewer approves the `release` environment. Crates already published at that version are skipped, so a
   failed run can be re-run.

To rehearse without publishing, run the `Release` workflow manually from the Actions tab with `dry-run` on (the
default). It runs `cargo publish --workspace --dry-run` in a job with no publishing permissions.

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
