"""Column and parameter types.

This file runs inside the wasm interpreter, which has no standard library. See `_compat`.
"""

from stdb_module._compat import TYPE_CHECKING, Any
from stdb_module._values import ConnectionId, Identity, ScheduleAt, TimeDuration, Timestamp

# A descriptor is a type name such as "u32", or ("array", inner) / ("option", inner).
Descriptor = Any

if TYPE_CHECKING:
    # Type checkers see plain Python types. Only the runtime needs the width.
    u8 = int
    u16 = int
    u32 = int
    u64 = int
    i8 = int
    i16 = int
    i32 = int
    i64 = int
    f32 = float
else:

    class _Primitive:
        """A sized number type. Used as a class annotation, for example `id: u32`."""

        __slots__ = ("name",)

        def __init__(self, name):
            self.name = name

        def __or__(self, other):
            if other is not None:
                raise TypeError(f"only `{self.name} | None` is supported, got `| {other!r}`")
            return _Optional(self)

        def __repr__(self):
            return self.name

    class _Optional:
        __slots__ = ("inner",)

        def __init__(self, inner):
            self.inner = inner

    u8 = _Primitive("u8")
    u16 = _Primitive("u16")
    u32 = _Primitive("u32")
    u64 = _Primitive("u64")
    i8 = _Primitive("i8")
    i16 = _Primitive("i16")
    i32 = _Primitive("i32")
    i64 = _Primitive("i64")
    f32 = _Primitive("f32")

_PLAIN = {
    bool: "bool",
    str: "string",
    float: "f64",
    Identity: "identity",
    ConnectionId: "connection_id",
    Timestamp: "timestamp",
    TimeDuration: "time_duration",
    ScheduleAt: "schedule_at",
}
_UNION_TYPE = type(int | None)
_NONE_TYPE = type(None)


def _is_union(annotation: Any) -> bool:
    return type(annotation) is _UNION_TYPE


def _describe_composite(annotation: Any, where: str) -> Descriptor:
    table_name = getattr(annotation, "__stdb_table__", None)
    if table_name is not None:
        return ("row", table_name)
    kind = type(annotation).__name__
    if kind == "_Primitive":
        return annotation.name
    if kind == "_Optional":
        return ("option", describe_type(annotation.inner, where))
    if getattr(annotation, "__origin__", None) is list:
        args = annotation.__args__
        if len(args) != 1:
            raise TypeError(f"{where}: list needs exactly one element type, got {annotation!r}")
        return ("array", describe_type(args[0], where))
    if _is_union(annotation):
        args = [arg for arg in annotation.__args__ if arg is not _NONE_TYPE]
        if len(args) != 1 or len(args) == len(annotation.__args__):
            raise TypeError(f"{where}: only `T | None` unions are supported, got {annotation!r}")
        return ("option", describe_type(args[0], where))
    raise TypeError(f"{where}: unsupported type {annotation!r}")


def describe_type(annotation: Any, where: str) -> Descriptor:
    """Turn an annotation into a descriptor. `where` names the field for error messages."""
    if annotation is int:
        raise TypeError(f"{where}: `int` has no fixed size, use one of u8, u16, u32, u64, i8, i16, i32, i64")
    if annotation in _PLAIN:
        return _PLAIN[annotation]
    return _describe_composite(annotation, where)
