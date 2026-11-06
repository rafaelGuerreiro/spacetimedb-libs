"""What a reducer receives: `ReducerContext` and its `db` and `rng`."""

from stdb_module import _host
from stdb_module._compat import Any, Generic, TypeVar

_U64 = 1 << 64
_IDENTITY_SIZE = 32

Row = TypeVar("Row")


class Identity:
    """The 32 byte identity of a caller."""

    __slots__ = ("_bytes",)

    def __init__(self, raw: bytes) -> None:
        if len(raw) != _IDENTITY_SIZE:
            raise ValueError(f"identity must be {_IDENTITY_SIZE} bytes, got {len(raw)}")
        self._bytes = bytes(raw)

    def to_bytes(self) -> bytes:
        return self._bytes

    def hex(self) -> str:
        # The host prints identities big-endian while the ABI passes little-endian.
        return bytes(reversed(self._bytes)).hex()

    def __eq__(self, other: object) -> bool:
        return isinstance(other, Identity) and self._bytes == other._bytes

    def __hash__(self) -> int:
        return hash(self._bytes)

    def __repr__(self) -> str:
        return f"Identity({self.hex()})"


class Rng:
    """Deterministic random numbers, seeded from the reducer timestamp like `ctx.rng()` in Rust.

    Use this, never a wall clock or OS randomness: the host may replay a reducer.
    """

    def random_u64(self) -> int:
        value: int = _host.backend().random_u64()
        return value

    def random(self) -> float:
        """A float in [0, 1)."""
        return (self.random_u64() >> 11) / (1 << 53)

    def randrange(self, stop: int) -> int:
        """An int in [0, stop), without modulo bias."""
        if stop <= 0:
            raise ValueError(f"stop must be positive, got {stop}")
        limit = _U64 - (_U64 % stop)
        while True:
            value = self.random_u64()
            if value < limit:
                return value % stop


class UniqueIndex(Generic[Row]):
    """Look up, replace or remove the one row with a given key. For primary key and unique columns."""

    def __init__(self, table: Any, index: Any) -> None:
        self._table = table
        self._index = index

    def find(self, *key: Any) -> "Row | None":
        rows = _host.backend().find(self._table.name, self._index.accessor, key)
        return self._table.cls._from_values(rows[0]) if rows else None

    def update(self, row: Row) -> Row:
        """Replace the row that has the same key as `row`. Raises if there is none."""
        _check_row(self._table, row)
        values = _host.backend().update(self._table.name, self._index.accessor, row._values())  # type: ignore[attr-defined]
        return self._table.cls._from_values(values)  # type: ignore[no-any-return]

    def delete(self, *key: Any) -> bool:
        return bool(_host.backend().delete_by_index(self._table.name, self._index.accessor, key))


class BTreeIndex(Generic[Row]):
    """All rows that match a key. Pass one value per indexed column."""

    def __init__(self, table: Any, index: Any) -> None:
        self._table = table
        self._index = index

    def filter(self, *key: Any) -> list[Row]:
        rows = _host.backend().find(self._table.name, self._index.accessor, key)
        return [self._table.cls._from_values(values) for values in rows]

    def delete(self, *key: Any) -> int:
        """Remove every matching row, and return how many there were."""
        return int(_host.backend().delete_by_index(self._table.name, self._index.accessor, key))


def _check_row(table: Any, row: Any) -> None:
    if type(row) is not table.cls:
        raise TypeError(f"table {table.name!r} stores {table.cls.__name__}, got {type(row).__name__}")


class TableHandle(Generic[Row]):
    """Insert, scan and delete rows of one table. Each index adds an attribute named after it."""

    def __init__(self, table: Any) -> None:
        self._table = table
        for index in table.indexes:
            setattr(self, index.accessor, (UniqueIndex if index.unique else BTreeIndex)(table, index))

    if False:

        def __getattr__(self, name: str) -> Any: ...

    def insert(self, row: Row) -> Row:
        """Insert a row. The result has generated values filled in, for example an `auto_inc` id."""
        _check_row(self._table, row)
        values = _host.backend().insert(self._table.name, row._values())  # type: ignore[attr-defined]
        return self._table.cls._from_values(values)  # type: ignore[no-any-return]

    def iter(self) -> list[Row]:
        """All rows, in the order the host returns them."""
        return [self._table.cls._from_values(values) for values in _host.backend().scan(self._table.name)]

    def count(self) -> int:
        return int(_host.backend().count(self._table.name))

    def delete(self, row: Row) -> bool:
        """Remove this exact row. Returns whether it was there."""
        _check_row(self._table, row)
        return bool(_host.backend().delete_row(self._table.name, row._values()))  # type: ignore[attr-defined]


class Db:
    """One attribute per table, named after the table. Look-ups are dynamic, so rows are not typed."""

    def __init__(self, tables: Any) -> None:
        for table in tables:
            setattr(self, table.name, TableHandle(table))

    if False:

        def __getattr__(self, name: str) -> TableHandle[Any]: ...


class ReducerContext:
    def __init__(self, tables: Any, sender: bytes, connection_id: bytes | None, timestamp_micros: int) -> None:
        self.sender = Identity(sender)
        self.connection_id = connection_id
        self.timestamp_micros = timestamp_micros
        self.db = Db(tables)
        self.rng = Rng()
