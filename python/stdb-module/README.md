# stdb-module

Write SpacetimeDB 2.x backend modules in Python.

```python
from stdb_module import ReducerContext, log, reducer, table, u32


@table(name="player", public=True)
class Player:
    id: u32
    name: str
    nickname: str | None
    tags: list[str]


@reducer
def add_player(ctx: ReducerContext, id: u32, name: str, nickname: str | None, tags: list[str]) -> None:
    log.info(f"add_player {id}")
    ctx.db.player.insert(Player(id=id, name=name, nickname=nickname, tags=tags))
```

See [examples/hello](examples/hello) for a module that is verified against a local SpacetimeDB.

## Build and publish

SpacetimeDB loads wasm, and no host support for Python exists, so the module is a wasm file that contains
[RustPython](https://github.com/RustPython/RustPython) plus your code. You need a Rust toolchain with the
`wasm32-unknown-unknown` target, and optionally `wasm-opt`.

```bash
scripts/build-wasm.sh examples/hello hello.wasm
spacetime publish --bin-path hello.wasm my-database
```

`main.py` in the module directory is the entry point. It must import every other module of yours.

## How it works

- `src/stdb_module` is the Python API (decorators, `ReducerContext`, types). It is pure Python and also runs
  natively, so you can unit test with a fake host (see `tests/conftest.py`).
- `runtime/` is a Rust crate that builds the wasm. It exports `__describe_module__` and `__call_reducer__`,
  runs the interpreter, and gives Python one native module, `_stdb_host` (insert, scan, log, random).
- Python declares tables and reducers as plain values. The runtime turns them into the module definition and
  does all BSATN encoding, tested against `spacetimedb-sats`.

## Determinism

A reducer can be replayed, so it must give the same result every time.

- Randomness: `ctx.rng` only. It is seeded from the reducer timestamp, like `ctx.rng()` in the Rust SDK.
- Time: `ctx.timestamp_micros` only. There is no `time`, `random` or `os`: the interpreter has no standard library.
- Hashing and `set` order do not depend on a random seed. The example's `fingerprint` reducer prints the same
  values on every module instance.
- Do not keep state in Python globals. The host may create a new module instance at any time.

## Limits today

- **No standard library.** `import json`, `dataclasses`, `typing` and friends fail. Plan: freeze an allowlist.
- **Size.** About 8 MB with `wasm-opt`. Freezing bytecode at build time and dropping the in-wasm compiler would
  save about 2 MB (measured), but is not done. RustPython itself is roughly 5 MB.
- **Types:** `bool`, `u8`..`u64`, `i8`..`i64`, `f32`, `float` (f64), `str`, `list[T]`, `T | None`. A bare `int`
  is rejected because it has no width.
- **Tables:** `insert` and a full scan with `iter()`. No indexes, primary keys, unique columns, update or delete.
- **Not done:** lifecycle reducers (`init`, `client_connected`), scheduled reducers, views, procedures,
  `Identity` / `Timestamp` as column types, and a CLI that wraps `build-wasm.sh`.
- **Pinned RustPython.** `rustpython-vm` 0.6.0 does not build against the newest `ruff` crates, so
  `runtime/Cargo.lock` pins them to 0.16.5. Keep the lockfile. Do not run a blanket `cargo update`.
- **Load errors show up at publish.** If `main.py` fails to import, the error is printed by `spacetime publish`
  as an "invalid identifier" message that contains the Python error text.

## Tests

```bash
uv run pytest                      # from python/
cd runtime && cargo test           # BSATN codec, schema, rng
```
