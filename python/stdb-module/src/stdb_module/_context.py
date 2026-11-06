"""What a reducer receives: `ReducerContext` and its `db` and `rng`."""

from stdb_module import _host
from stdb_module._codec import to_raw
from stdb_module._compat import Any, Generic, TypeVar
from stdb_module._values import ConnectionId, Identity, Timestamp

_U64 = 1 << 64

Row = TypeVar("Row")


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
        rows = _host.backend().find(self._table.name, self._index.accessor, _raw_key(self._table, self._index, key))
        return self._table.cls._from_values(rows[0]) if rows else None

    def update(self, row: Row) -> Row:
        """Replace the row that has the same key as `row`. Raises if there is none."""
        _check_row(self._table, row)
        values = _host.backend().update(self._table.name, self._index.accessor, row._values())  # type: ignore[attr-defined]
        return self._table.cls._from_values(values)  # type: ignore[no-any-return]

    def delete(self, *key: Any) -> bool:
        return bool(
            _host.backend().delete_by_index(self._table.name, self._index.accessor, _raw_key(self._table, self._index, key))
        )


class BTreeIndex(Generic[Row]):
    """All rows that match a key. Pass one value per indexed column."""

    def __init__(self, table: Any, index: Any) -> None:
        self._table = table
        self._index = index

    def filter(self, *key: Any) -> list[Row]:
        rows = _host.backend().find(self._table.name, self._index.accessor, _raw_key(self._table, self._index, key))
        return [self._table.cls._from_values(values) for values in rows]

    def delete(self, *key: Any) -> int:
        """Remove every matching row, and return how many there were."""
        return int(
            _host.backend().delete_by_index(self._table.name, self._index.accessor, _raw_key(self._table, self._index, key))
        )


def _raw_key(table: Any, index: Any, key: tuple[Any, ...]) -> tuple[Any, ...]:
    """The key as the host wants it: ids and times as bytes and ints. A wrong length is left for the host to report."""
    descriptors = dict(table.columns)
    return tuple(to_raw(descriptors[column], value) for column, value in zip(index.columns, key, strict=False)) + tuple(
        key[len(index.columns) :]
    )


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


class ReadOnlyUniqueIndex(Generic[Row]):
    """Look up the one row with a given key."""

    def __init__(self, table: Any, index: Any) -> None:
        self._inner = UniqueIndex[Row](table, index)

    def find(self, *key: Any) -> "Row | None":
        return self._inner.find(*key)


class ReadOnlyBTreeIndex(Generic[Row]):
    """All rows that match a key."""

    def __init__(self, table: Any, index: Any) -> None:
        self._inner = BTreeIndex[Row](table, index)

    def filter(self, *key: Any) -> list[Row]:
        return self._inner.filter(*key)


class ReadOnlyTableHandle(Generic[Row]):
    """Read rows of one table, for views. Views cannot write."""

    def __init__(self, table: Any) -> None:
        self._table = table
        for index in table.indexes:
            setattr(self, index.accessor, (ReadOnlyUniqueIndex if index.unique else ReadOnlyBTreeIndex)(table, index))

    if False:

        def __getattr__(self, name: str) -> Any: ...

    def iter(self) -> list[Row]:
        return [self._table.cls._from_values(values) for values in _host.backend().scan(self._table.name)]

    def count(self) -> int:
        return int(_host.backend().count(self._table.name))


class ReadOnlyDb:
    """Like `Db`, but only for reading."""

    def __init__(self, tables: Any) -> None:
        for table in tables:
            setattr(self, table.name, ReadOnlyTableHandle(table))

    if False:

        def __getattr__(self, name: str) -> ReadOnlyTableHandle[Any]: ...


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
        self.connection_id = None if connection_id is None else ConnectionId(connection_id)
        self.timestamp_micros = timestamp_micros
        self.timestamp = Timestamp(timestamp_micros)
        self.db = Db(tables)
        self.rng = Rng()

    @property
    def module_identity(self) -> Identity:
        """The identity of this database. It is the sender of scheduled reducer calls."""
        return Identity(_host.backend().module_identity())


class ViewContext:
    """What a view receives: who is asking, and read-only access to the tables."""

    def __init__(self, tables: Any, sender: bytes) -> None:
        self.sender = Identity(sender)
        self.db = ReadOnlyDb(tables)


class AnonymousViewContext:
    """What an anonymous view receives. It does not know who is asking, so its result is shared by everyone."""

    def __init__(self, tables: Any) -> None:
        self.db = ReadOnlyDb(tables)
