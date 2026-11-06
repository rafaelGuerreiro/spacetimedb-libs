import pytest

from stdb_module import Identity, ReducerContext, _registry, log, table, u32

from .conftest import FakeHost

SENDER = bytes(range(32))


def _ctx() -> ReducerContext:
    return ReducerContext(_registry._tables, SENDER, None, 0)


def test_identity_hex_is_big_endian_of_the_little_endian_abi_bytes() -> None:
    assert Identity(bytes(range(32))).hex() == bytes(reversed(range(32))).hex()


def test_identity_needs_32_bytes() -> None:
    with pytest.raises(ValueError, match="32 bytes, got 3"):
        Identity(b"abc")


def test_insert_then_iter_round_trips_rows(host: FakeHost) -> None:
    @table(name="player")
    class Player:
        id: u32
        name: str

    ctx = _ctx()
    ctx.db.player.insert(Player(1, "ana"))
    ctx.db.player.insert(Player(2, "bo"))

    assert ctx.db.player.iter() == [Player(1, "ana"), Player(2, "bo")]


def test_insert_rejects_a_row_of_another_table(host: FakeHost) -> None:
    @table(name="player")
    class Player:
        id: u32

    @table(name="item")
    class Item:
        id: u32

    with pytest.raises(TypeError, match="table 'player' stores Player, got Item"):
        _ctx().db.player.insert(Item(1))


def test_randrange_stays_in_range_and_uses_the_host_stream(host: FakeHost) -> None:
    rng = _ctx().rng

    assert [rng.randrange(3) for _ in range(4)] == [1, 2, 0, 1]
    assert 0.0 <= rng.random() < 1.0


def test_randrange_rejects_non_positive_stop(host: FakeHost) -> None:
    with pytest.raises(ValueError, match="stop must be positive"):
        _ctx().rng.randrange(0)


def test_log_forwards_level_and_text_to_the_host(host: FakeHost) -> None:
    log.info("hello")
    log.error(42)

    assert host.logs == [(2, "hello"), (0, "42")]
