"""Value types that cross the host boundary as plain bytes and ints."""

from stdb_module._compat import Any

_IDENTITY_SIZE = 32
_CONNECTION_ID_SIZE = 16


class _Bytes:
    """A fixed-size id, kept as the little-endian bytes the ABI uses."""

    __slots__ = ("_bytes",)
    _size = 0

    def __init__(self, raw: bytes) -> None:
        if len(raw) != self._size:
            raise ValueError(f"{type(self).__name__} must be {self._size} bytes, got {len(raw)}")
        self._bytes = bytes(raw)

    def to_bytes(self) -> bytes:
        return self._bytes

    def hex(self) -> str:
        # The host prints ids big-endian while the ABI passes little-endian.
        return bytes(reversed(self._bytes)).hex()

    def __eq__(self, other: object) -> bool:
        return type(other) is type(self) and self._bytes == other._bytes

    def __hash__(self) -> int:
        return hash(self._bytes)

    def __repr__(self) -> str:
        return f"{type(self).__name__}({self.hex()})"


class Identity(_Bytes):
    """The 32 byte identity of a caller or of the module."""

    __slots__ = ()
    _size = _IDENTITY_SIZE


class ConnectionId(_Bytes):
    """The 16 byte id of a client connection."""

    __slots__ = ()
    _size = _CONNECTION_ID_SIZE


class TimeDuration:
    """A signed span of time, in microseconds."""

    __slots__ = ("micros",)

    def __init__(self, micros: int) -> None:
        self.micros = micros

    @classmethod
    def from_seconds(cls, seconds: float) -> "TimeDuration":
        return cls(round(seconds * 1_000_000))

    def __eq__(self, other: object) -> bool:
        return isinstance(other, TimeDuration) and self.micros == other.micros

    def __hash__(self) -> int:
        return hash(self.micros)

    def __repr__(self) -> str:
        return f"TimeDuration({self.micros}us)"


class Timestamp:
    """A point in time, in microseconds since the unix epoch. Comes from the host, never from a clock."""

    __slots__ = ("micros",)

    def __init__(self, micros: int) -> None:
        self.micros = micros

    def __add__(self, other: TimeDuration) -> "Timestamp":
        if not isinstance(other, TimeDuration):
            return NotImplemented
        return Timestamp(self.micros + other.micros)

    def __eq__(self, other: object) -> bool:
        return isinstance(other, Timestamp) and self.micros == other.micros

    def __hash__(self) -> int:
        return hash(self.micros)

    def __repr__(self) -> str:
        return f"Timestamp({self.micros}us)"


class ScheduleAt:
    """When a scheduled reducer runs: once at a time, or repeatedly at an interval."""

    __slots__ = ("duration", "time")

    def __init__(self, time: Timestamp | None = None, duration: TimeDuration | None = None) -> None:
        if (time is None) == (duration is None):
            raise ValueError("ScheduleAt needs exactly one of time or duration, use ScheduleAt.at() or ScheduleAt.every()")
        self.time = time
        self.duration = duration

    @classmethod
    def at(cls, time: Timestamp) -> "ScheduleAt":
        return cls(time=time)

    @classmethod
    def every(cls, duration: TimeDuration) -> "ScheduleAt":
        return cls(duration=duration)

    def __eq__(self, other: object) -> bool:
        return isinstance(other, ScheduleAt) and self.time == other.time and self.duration == other.duration

    def __hash__(self) -> int:
        return hash((self.time, self.duration))

    def __repr__(self) -> str:
        return f"ScheduleAt.at({self.time!r})" if self.time is not None else f"ScheduleAt.every({self.duration!r})"


def to_raw_schedule_at(value: ScheduleAt) -> tuple[str, int]:
    if value.time is not None:
        return ("time", value.time.micros)
    assert value.duration is not None
    return ("interval", value.duration.micros)


def from_raw_schedule_at(raw: Any) -> ScheduleAt:
    kind, micros = raw
    if kind == "time":
        return ScheduleAt.at(Timestamp(micros))
    if kind == "interval":
        return ScheduleAt.every(TimeDuration(micros))
    raise ValueError(f"unknown ScheduleAt kind {kind!r}")
