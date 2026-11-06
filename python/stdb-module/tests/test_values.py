import pytest

from stdb_module import (
    ConnectionId,
    Identity,
    ReducerContext,
    ScheduleAt,
    TimeDuration,
    Timestamp,
    _registry,
    column,
    reducer,
    table,
    u32,
)

from .conftest import MODULE_IDENTITY, FakeHost

SENDER = bytes(range(32))


def _ctx(connection_id: bytes | None = None) -> ReducerContext:
    return ReducerContext(_registry._tables, SENDER, connection_id, 1_000)


def test_identity_hex_is_big_endian_of_the_little_endian_abi_bytes() -> None:
    assert Identity(bytes(range(32))).hex() == bytes(reversed(range(32))).hex()


def test_ids_need_their_exact_size() -> None:
    with pytest.raises(ValueError, match="Identity must be 32 bytes, got 3"):
        Identity(b"abc")
    with pytest.raises(ValueError, match="ConnectionId must be 16 bytes, got 3"):
        ConnectionId(b"abc")


def test_identity_and_connection_id_are_different_types() -> None:
    assert Identity(bytes(32)) != ConnectionId(bytes(16))


def test_context_exposes_typed_sender_connection_time_and_module_identity(host: FakeHost) -> None:
    ctx = _ctx(connection_id=bytes(range(16)))

    assert ctx.sender == Identity(SENDER)
    assert ctx.connection_id == ConnectionId(bytes(range(16)))
    assert ctx.timestamp == Timestamp(1_000)
    assert ctx.timestamp_micros == 1_000
    assert ctx.module_identity == Identity(MODULE_IDENTITY)


def test_no_connection_is_none(host: FakeHost) -> None:
    assert _ctx().connection_id is None


def test_timestamp_plus_duration() -> None:
    assert Timestamp(10) + TimeDuration.from_seconds(1.5) == Timestamp(1_500_010)


def test_schedule_at_needs_exactly_one_of_time_or_duration() -> None:
    with pytest.raises(ValueError, match="exactly one"):
        ScheduleAt()
    with pytest.raises(ValueError, match="exactly one"):
        ScheduleAt(time=Timestamp(1), duration=TimeDuration(1))


def test_special_types_round_trip_through_a_table(host: FakeHost) -> None:
    @table(name="event")
    class Event:
        who: Identity
        at: Timestamp
        every: TimeDuration
        when: ScheduleAt
        others: list[Identity]
        conn: ConnectionId | None

    ctx = _ctx()
    row = Event(Identity(SENDER), Timestamp(5), TimeDuration(7), ScheduleAt.every(TimeDuration(9)), [Identity(SENDER)], None)

    ctx.db.event.insert(row)

    assert host.rows["event"] == [(SENDER, 5, 7, ("interval", 9), [SENDER], None)]
    assert ctx.db.event.iter() == [row]


def test_keys_of_special_types_are_converted_for_the_host(host: FakeHost) -> None:
    @table(name="member")
    class Member:
        who: Identity = column(primary_key=True)
        level: u32

    db = _ctx().db
    db.member.insert(Member(Identity(SENDER), 3))

    assert db.member.who.find(Identity(SENDER)) == Member(Identity(SENDER), 3)
    assert db.member.who.delete(Identity(SENDER)) is True


def test_reducer_arguments_arrive_as_typed_values(host: FakeHost) -> None:
    seen: list[object] = []

    @reducer
    def hello(ctx: ReducerContext, who: Identity, at: Timestamp, many: list[Identity]) -> None:
        seen.extend([who, at, many])

    _registry.call_reducer(0, SENDER, None, 0, (SENDER, 42, [SENDER]))

    assert seen == [Identity(SENDER), Timestamp(42), [Identity(SENDER)]]
