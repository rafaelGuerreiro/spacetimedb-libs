import pytest

from stdb_module import ReducerContext, _registry, reducer, table, u32

from .conftest import FakeHost

SENDER = bytes(range(32))


def _define_player() -> type:
    @table(name="player", public=True)
    class Player:
        id: u32
        name: str

    return Player


def test_describe_lists_columns_in_declaration_order(host: FakeHost) -> None:
    _define_player()

    tables, reducers, _ = _registry.describe()

    assert tables == [
        {
            "name": "player",
            "public": True,
            "columns": [("id", "u32"), ("name", "string")],
            "primary_key": None,
            "auto_inc": [],
            "indexes": [],
            "schedule": None,
        }
    ]
    assert reducers == []


def test_table_class_accepts_positional_and_keyword_columns(host: FakeHost) -> None:
    player = _define_player()

    assert player(1, "ana") == player(id=1, name="ana")
    assert repr(player(1, "ana")) == "Player(id=1, name='ana')"


def test_table_class_rejects_missing_and_unknown_columns(host: FakeHost) -> None:
    player = _define_player()

    with pytest.raises(TypeError, match="missing columns \\['name'\\]"):
        player(id=1)
    with pytest.raises(TypeError, match="no column 'age'"):
        player(id=1, name="a", age=3)


def test_duplicate_table_name_is_rejected(host: FakeHost) -> None:
    _define_player()

    with pytest.raises(ValueError, match="already registered"):
        _define_player()


def test_table_without_columns_is_rejected(host: FakeHost) -> None:
    with pytest.raises(TypeError, match="no annotated columns"):

        @table(name="empty")
        class Empty:
            pass


def test_reducer_params_skip_the_context(host: FakeHost) -> None:
    @reducer
    def add(ctx: ReducerContext, id: u32, name: str) -> None:
        pass

    assert _registry.describe()[1] == [("add", [("id", "u32"), ("name", "string")], None)]


def test_reducer_requires_annotations_and_a_context(host: FakeHost) -> None:
    with pytest.raises(TypeError, match="parameter 'x' needs a type annotation"):

        @reducer
        def untyped(ctx: ReducerContext, x) -> None:  # type: ignore[no-untyped-def]
            pass

    with pytest.raises(TypeError, match="ReducerContext as its first parameter"):

        @reducer
        def no_ctx() -> None:
            pass


def test_reducer_name_can_be_set_explicitly(host: FakeHost) -> None:
    @reducer(name="renamed")
    def original(ctx: ReducerContext) -> None:
        pass

    assert _registry.describe()[1] == [("renamed", [], None)]


def test_call_reducer_runs_the_function_with_context_and_args(host: FakeHost) -> None:
    player = _define_player()

    @reducer
    def add(ctx: ReducerContext, id: u32, name: str) -> None:
        assert ctx.sender.to_bytes() == SENDER
        assert ctx.timestamp_micros == 42
        ctx.db.player.insert(player(id=id, name=name))

    _registry.call_reducer(0, SENDER, None, 42, (7, "ana"))

    assert host.rows == {"player": [(7, "ana")]}


def test_reducer_exception_propagates_to_the_caller(host: FakeHost) -> None:
    @reducer
    def boom(ctx: ReducerContext) -> None:
        raise ValueError("bad input")

    with pytest.raises(ValueError, match="bad input"):
        _registry.call_reducer(0, SENDER, None, 0, ())
