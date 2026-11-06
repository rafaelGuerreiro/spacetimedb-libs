"""Converts values between what Python code sees and what crosses the host boundary.

The host side speaks bytes and ints for ids and times. The descriptors from `_types` say which is which.
"""

from stdb_module._compat import Any
from stdb_module._values import (
    ConnectionId,
    Identity,
    TimeDuration,
    Timestamp,
    from_raw_schedule_at,
    to_raw_schedule_at,
)

# Row classes by table name, filled in by the `table` decorator. Reducers of scheduled tables take a row.
_row_classes: dict[str, Any] = {}

_SCALAR_TO_RAW: dict[str, Any] = {
    "identity": lambda value: value.to_bytes(),
    "connection_id": lambda value: value.to_bytes(),
    "timestamp": lambda value: value.micros,
    "time_duration": lambda value: value.micros,
    "schedule_at": to_raw_schedule_at,
}

_SCALAR_FROM_RAW: dict[str, Any] = {
    "identity": Identity,
    "connection_id": ConnectionId,
    "timestamp": Timestamp,
    "time_duration": TimeDuration,
    "schedule_at": from_raw_schedule_at,
}


def to_raw(desc: Any, value: Any) -> Any:
    if desc in _SCALAR_TO_RAW:
        return _SCALAR_TO_RAW[desc](value)
    if not isinstance(desc, tuple):
        return value
    kind, inner = desc
    if kind == "array":
        return [to_raw(inner, item) for item in value]
    if kind == "option":
        return None if value is None else to_raw(inner, value)
    return value._values() if kind == "row" else value


def from_raw(desc: Any, raw: Any) -> Any:
    if desc in _SCALAR_FROM_RAW:
        return _SCALAR_FROM_RAW[desc](raw)
    if not isinstance(desc, tuple):
        return raw
    kind, inner = desc
    if kind == "array":
        return [from_raw(inner, item) for item in raw]
    if kind == "option":
        return None if raw is None else from_raw(inner, raw)
    return _row_classes[inner]._from_values(raw) if kind == "row" else raw
