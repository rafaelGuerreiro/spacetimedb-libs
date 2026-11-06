from collections.abc import Iterator

import pytest

from stdb_module import _host, _registry


class FakeHost:
    """Speaks the same plain-value protocol as the native `_stdb_host` module."""

    def __init__(self) -> None:
        self.rows: dict[str, list[tuple[object, ...]]] = {}
        self.logs: list[tuple[int, str]] = []
        self._next_random = 0

    def insert(self, table: str, values: tuple[object, ...]) -> None:
        self.rows.setdefault(table, []).append(values)

    def scan(self, table: str) -> list[tuple[object, ...]]:
        return list(self.rows.get(table, []))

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
