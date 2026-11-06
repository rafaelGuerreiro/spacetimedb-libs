from collections.abc import Iterator

import pytest

from stdb_module import _host, _registry

MODULE_IDENTITY = bytes(range(100, 132))


class FakeHost:
    """Speaks the same plain-value protocol as the native `_stdb_host` module, with real key semantics."""

    def __init__(self) -> None:
        self.rows: dict[str, list[tuple[object, ...]]] = {}
        self.logs: list[tuple[int, str]] = []
        self._next_random = 0
        self._next_auto = 0

    def _table(self, name: str) -> _registry._Table:
        return next(t for t in _registry._tables if t.name == name)

    def _positions(self, table: _registry._Table, accessor: str) -> list[int]:
        fields = [name for name, _ in table.columns]
        index = next(i for i in table.indexes if i.accessor == accessor)
        return [fields.index(col) for col in index.columns]

    def _unique_positions(self, table: _registry._Table) -> list[list[int]]:
        return [self._positions(table, i.accessor) for i in table.indexes if i.unique]

    def insert(self, table: str, values: tuple[object, ...]) -> tuple[object, ...]:
        definition = self._table(table)
        fields = [name for name, _ in definition.columns]
        row = list(values)
        for col in definition.auto_inc:
            if row[fields.index(col)] == 0:
                self._next_auto += 1
                row[fields.index(col)] = self._next_auto
        stored = self.rows.setdefault(table, [])
        for positions in self._unique_positions(definition):
            if any(all(r[p] == row[p] for p in positions) for r in stored):
                raise RuntimeError(f"unique constraint violated on table {table!r}")
        stored.append(tuple(row))
        return tuple(row)

    def scan(self, table: str) -> list[tuple[object, ...]]:
        return list(self.rows.get(table, []))

    def count(self, table: str) -> int:
        return len(self.rows.get(table, []))

    def find(self, table: str, index: str, key: tuple[object, ...]) -> list[tuple[object, ...]]:
        positions = self._positions(self._table(table), index)
        return [r for r in self.rows.get(table, []) if tuple(r[p] for p in positions) == key]

    def update(self, table: str, index: str, values: tuple[object, ...]) -> tuple[object, ...]:
        positions = self._positions(self._table(table), index)
        key = tuple(values[p] for p in positions)
        stored = self.rows.get(table, [])
        for i, r in enumerate(stored):
            if tuple(r[p] for p in positions) == key:
                stored[i] = values
                return values
        raise RuntimeError(f"no row with key {key} in table {table!r}")

    def delete_by_index(self, table: str, index: str, key: tuple[object, ...]) -> int:
        matching = self.find(table, index, key)
        self.rows[table] = [r for r in self.rows.get(table, []) if r not in matching]
        return len(matching)

    def delete_row(self, table: str, values: tuple[object, ...]) -> int:
        before = len(self.rows.get(table, []))
        self.rows[table] = [r for r in self.rows.get(table, []) if r != values]
        return before - len(self.rows[table])

    def module_identity(self) -> bytes:
        return MODULE_IDENTITY

    def log(self, level: int, message: str) -> None:
        self.logs.append((level, message))

    def random_u64(self) -> int:
        self._next_random += 1
        return self._next_random


@pytest.fixture
def host() -> Iterator[FakeHost]:
    fake = FakeHost()
    _host.set_backend(fake)
    _registry._reset()
    yield fake
    _registry._reset()
    _host.set_backend(None)
