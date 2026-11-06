# stdb-module

Write SpacetimeDB 2.x backend modules in Python.

## Status

Early scaffold. A SpacetimeDB module is a core wasm module, so the host and the module talk through a fixed ABI:

- The module imports host functions from `spacetime_10.0` ... `spacetime_10.6`.
- The module exports `__describe_module__`, `__call_reducer__` and friends.

What exists today is `stdb_module.abi`: the ABI names and the decoding of the caller `Identity` and `ConnectionId`
from the `__call_reducer__` arguments.

## Not decided yet

How Python code becomes that wasm module. The tooling that exists does not fit directly:

- `componentize-py` builds wasm components, not the core modules SpacetimeDB loads.
- CPython for wasm needs WASI imports, which the SpacetimeDB host does not provide.

Embedding an interpreter that builds for `wasm32-unknown-unknown` in a Rust shim is the likely route. It needs a
decision before more code goes in here.
