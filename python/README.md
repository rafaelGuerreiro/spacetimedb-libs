# python

Python projects for SpacetimeDB 2.x. This is a [uv](https://docs.astral.sh/uv/) workspace.

| Project | Import | Purpose |
| --- | --- | --- |
| [`stdb-module`](stdb-module) | `stdb_module` | Backend: write a module in Python and run it as wasm (RustPython). Works end to end, see its README for limits. |
| [`stdb-sdk`](stdb-sdk) | `stdb_sdk` | Frontend: Python client for SpacetimeDB (v2 websocket protocol). |

The distribution names use the `stdb-` prefix like the Rust crates. `spacetimedb-sdk` is already taken on PyPI.

`stdb-module` publishes and runs on a local SpacetimeDB. `stdb-sdk` is still a scaffold. See each README for what exists today.

## Development

Run from `python/`.

```bash
uv sync
```

```bash
uv run ruff format
uv run ruff check
uv run mypy stdb-module stdb-sdk
uv run pytest
```

The wasm runtime of `stdb-module` is a separate Rust crate, see [stdb-module/README.md](stdb-module/README.md).
