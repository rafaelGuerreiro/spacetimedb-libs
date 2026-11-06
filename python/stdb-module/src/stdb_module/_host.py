"""Access to the host.

Inside the wasm module the runtime provides the native `_stdb_host` module. Anywhere else, for example in
unit tests, a fake is installed with `set_backend`. The backend speaks plain Python values: rows are tuples
in column order. The runtime does the BSATN encoding.

Backend functions: `insert(table, values)`, `scan(table) -> list[tuple]`, `log(level, message)`,
`random_u64() -> int`.
"""

from stdb_module._compat import Any


class _State:
    backend: Any = None


_state = _State()

try:
    import _stdb_host as _native  # type: ignore[import-not-found,unused-ignore]
except ImportError:
    pass
else:
    _state.backend = _native


def set_backend(backend: Any) -> None:
    _state.backend = backend


def backend() -> Any:
    if _state.backend is None:
        raise RuntimeError("no SpacetimeDB host: this code can only run inside a module or with a test backend")
    return _state.backend
