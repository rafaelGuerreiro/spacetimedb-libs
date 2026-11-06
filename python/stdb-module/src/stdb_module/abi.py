"""The wasm ABI contract between the SpacetimeDB host and a module.

Values here come from `spacetimedb-bindings-sys` and `spacetimedb` 2.14 (`rt.rs`). Re-check them when
the supported SpacetimeDB version moves.
"""

from typing import Final

# Host functions the module may import, one wasm import module per ABI minor version.
HOST_IMPORT_MODULES: Final = (
    "spacetime_10.0",
    "spacetime_10.1",
    "spacetime_10.2",
    "spacetime_10.3",
    "spacetime_10.4",
    "spacetime_10.5",
    "spacetime_10.6",
)

# Functions the module must export for the host to call.
EXPORT_DESCRIBE_MODULE: Final = "__describe_module__"
EXPORT_CALL_REDUCER: Final = "__call_reducer__"
EXPORT_CALL_PROCEDURE: Final = "__call_procedure__"
EXPORT_CALL_VIEW: Final = "__call_view__"
EXPORT_CALL_VIEW_ANON: Final = "__call_view_anon__"

# `__call_reducer__` returns this after writing the message to its error sink.
HOST_CALL_FAILURE: Final = 1

IDENTITY_SIZE: Final = 32
CONNECTION_ID_SIZE: Final = 16
_U64_BYTES: Final = 8


def _u64_parts_to_le_bytes(name: str, parts: tuple[int, ...]) -> bytes:
    for index, part in enumerate(parts):
        if not 0 <= part < 1 << (8 * _U64_BYTES):
            msg = f"{name} part {index} must fit in an unsigned 64-bit integer, got {part}"
            raise ValueError(msg)
    return b"".join(part.to_bytes(_U64_BYTES, "little") for part in parts)


def identity_from_parts(sender_0: int, sender_1: int, sender_2: int, sender_3: int) -> bytes:
    """Rebuild the caller `Identity` from the four u64 arguments of `__call_reducer__`.

    The host splits the 32 little-endian identity bytes into four u64 values, lowest bytes first.
    """
    return _u64_parts_to_le_bytes("sender", (sender_0, sender_1, sender_2, sender_3))


def connection_id_from_parts(conn_id_0: int, conn_id_1: int) -> bytes | None:
    """Rebuild the `ConnectionId` from the two u64 arguments of `__call_reducer__`.

    The host sends all zeros when the call has no connection, for example a scheduled reducer.
    """
    raw = _u64_parts_to_le_bytes("conn_id", (conn_id_0, conn_id_1))
    if not any(raw):
        return None
    return raw
