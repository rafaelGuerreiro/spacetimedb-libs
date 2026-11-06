import pytest

from stdb_module import (
    Identity,
    ReducerContext,
    ScheduleAt,
    TimeDuration,
    _registry,
    column,
    reducer,
    table,
    u64,
)

from .conftest import MODULE_IDENTITY, FakeHost

SENDER = bytes(range(32))


def test_lifecycle_reducers_are_reported_by_describe(host: FakeHost) -> None:
    @reducer(lifecycle="init")
    def setup(ctx: ReducerContext) -> None:
        pass

    @reducer(lifecycle="client_connected")
    def connected(ctx: ReducerContext) -> None:
        pass

    assert _registry.describe()[1] == [("setup", [], "init"), ("connected", [], "client_connected")]


def test_unknown_lifecycle_is_rejected(host: FakeHost) -> None:
    with pytest.raises(ValueError, match="lifecycle must be one of"):

        @reducer(lifecycle="startup")
        def bad(ctx: ReducerContext) -> None:
            pass


def test_lifecycle_reducer_takes_no_arguments(host: FakeHost) -> None:
    with pytest.raises(TypeError, match="takes only the ReducerContext"):

        @reducer(lifecycle="init")
        def bad(ctx: ReducerContext, extra: u64) -> None:
            pass


def test_a_lifecycle_has_one_reducer(host: FakeHost) -> None:
    @reducer(lifecycle="init")
    def first(ctx: ReducerContext) -> None:
        pass

    with pytest.raises(ValueError, match="already has a reducer"):

        @reducer(lifecycle="init")
        def second(ctx: ReducerContext) -> None:
            pass


def _define_reminders() -> type:
    @table(name="reminder", schedule="send_reminder")
    class Reminder:
        scheduled_id: u64 = column(primary_key=True, auto_inc=True)
        scheduled_at: ScheduleAt
        text: str

    return Reminder


def test_scheduled_table_is_described_with_its_reducer(host: FakeHost) -> None:
    reminder = _define_reminders()

    @reducer
    def send_reminder(ctx: ReducerContext, row: reminder) -> None:  # type: ignore[valid-type]
        pass

    (described,), _, _ = _registry.describe()

    assert described["schedule"] == ("scheduled_at", "send_reminder")


def test_scheduled_reducer_must_exist(host: FakeHost) -> None:
    _define_reminders()

    with pytest.raises(ValueError, match="no such reducer"):
        _registry.describe()


def test_scheduled_reducer_must_take_a_row_of_the_table(host: FakeHost) -> None:
    _define_reminders()

    @reducer
    def send_reminder(ctx: ReducerContext, text: str) -> None:
        pass

    with pytest.raises(TypeError, match="exactly one parameter, a row of table 'reminder'"):
        _registry.describe()


def test_scheduled_table_needs_its_columns(host: FakeHost) -> None:
    with pytest.raises(TypeError, match="scheduled_at: ScheduleAt"):

        @table(name="bad", schedule="x")
        class Bad:
            scheduled_id: u64 = column(primary_key=True, auto_inc=True)

    with pytest.raises(TypeError, match="scheduled_id: u64"):

        @table(name="bad2", schedule="x")
        class Bad2:
            scheduled_at: ScheduleAt


def test_scheduled_reducer_runs_for_the_database_with_the_row(host: FakeHost) -> None:
    reminder = _define_reminders()
    seen: list[object] = []

    @reducer
    def send_reminder(ctx: ReducerContext, row: reminder) -> None:  # type: ignore[valid-type]
        seen.append(row)

    row = reminder(1, ScheduleAt.every(TimeDuration(5)), "hi")
    _registry.call_reducer(0, MODULE_IDENTITY, None, 0, ((1, ("interval", 5), "hi"),))

    assert seen == [row]


def test_scheduled_reducer_refuses_other_callers(host: FakeHost) -> None:
    reminder = _define_reminders()

    @reducer
    def send_reminder(ctx: ReducerContext, row: reminder) -> None:  # type: ignore[valid-type]
        pass

    with pytest.raises(PermissionError, match="can only be run by the database itself"):
        _registry.call_reducer(0, SENDER, None, 0, ((1, ("interval", 5), "hi"),))


def test_identity_import_is_still_public() -> None:
    assert Identity(bytes(32)).hex() == "00" * 32
