# mypy: disable-error-code=no-any-return
import pytest

from stdb_module import (
    AnonymousViewContext,
    ReducerContext,
    ViewContext,
    _registry,
    column,
    table,
    u32,
    view,
)

from .conftest import FakeHost

SENDER = bytes(range(32))


def _define_player() -> type:
    @table(name="player", public=True)
    class Player:
        id: u32 = column(primary_key=True)
        level: u32 = column(index=True)

    return Player


def test_views_are_described_with_separate_indexes_per_kind(host: FakeHost) -> None:
    player = _define_player()

    @view
    def mine(ctx: ViewContext) -> list[player]:  # type: ignore[valid-type]
        return []

    @view(anonymous=True)
    def top(ctx: AnonymousViewContext, min_level: u32) -> list[player]:  # type: ignore[valid-type]
        return []

    @view
    def best(ctx: ViewContext) -> player | None:  # type: ignore[valid-type]
        return None

    described = _registry.describe()[2]

    assert described == [
        ("mine", [], ("array", ("row", "player")), False, 0),
        ("top", [("min_level", "u32")], ("array", ("row", "player")), True, 0),
        ("best", [], ("option", ("row", "player")), False, 1),
    ]


def test_view_needs_a_row_return_annotation(host: FakeHost) -> None:
    _define_player()

    with pytest.raises(TypeError, match="needs a return annotation"):

        @view
        def no_return(ctx: ViewContext):  # type: ignore[no-untyped-def]
            return []

    with pytest.raises(TypeError, match="must return list\\[Row\\] or Row \\| None"):

        @view
        def wrong(ctx: ViewContext) -> list[u32]:
            return []


def test_view_names_are_unique(host: FakeHost) -> None:
    player = _define_player()

    @view
    def mine(ctx: ViewContext) -> list[player]:  # type: ignore[valid-type]
        return []

    with pytest.raises(ValueError, match="already registered"):

        @view(name="mine")
        def other(ctx: ViewContext) -> list[player]:  # type: ignore[valid-type]
            return []


def test_call_view_returns_raw_rows_and_reads_through_the_context(host: FakeHost) -> None:
    player = _define_player()
    ReducerContext(_registry._tables, SENDER, None, 0).db.player.insert(player(1, 5))
    ReducerContext(_registry._tables, SENDER, None, 0).db.player.insert(player(2, 9))

    @view
    def strong(ctx: ViewContext, min_level: u32) -> list[player]:  # type: ignore[valid-type]
        return [p for p in ctx.db.player.iter() if p.level >= min_level]

    assert _registry.call_view(0, False, SENDER, (6,)) == [(2, 9)]


def test_option_view_returns_zero_or_one_rows(host: FakeHost) -> None:
    player = _define_player()
    ReducerContext(_registry._tables, SENDER, None, 0).db.player.insert(player(1, 5))

    @view
    def first(ctx: ViewContext) -> player | None:  # type: ignore[valid-type]
        return ctx.db.player.id.find(1)

    @view
    def missing(ctx: ViewContext) -> player | None:  # type: ignore[valid-type]
        return ctx.db.player.id.find(99)

    assert _registry.call_view(0, False, SENDER, ()) == [(1, 5)]
    assert _registry.call_view(1, False, SENDER, ()) == []


def test_anonymous_view_runs_without_a_sender(host: FakeHost) -> None:
    player = _define_player()
    ReducerContext(_registry._tables, SENDER, None, 0).db.player.insert(player(1, 5))

    @view(anonymous=True)
    def everyone(ctx: AnonymousViewContext) -> list[player]:  # type: ignore[valid-type]
        return ctx.db.player.level.filter(5)

    assert _registry.call_view(0, True, None, ()) == [(1, 5)]


def test_view_contexts_cannot_write(host: FakeHost) -> None:
    player = _define_player()

    @view
    def sneaky(ctx: ViewContext) -> list[player]:  # type: ignore[valid-type]
        ctx.db.player.insert(player(1, 1))
        return []

    with pytest.raises(AttributeError, match="insert"):
        _registry.call_view(0, False, SENDER, ())


def test_view_must_return_rows_of_its_table(host: FakeHost) -> None:
    player = _define_player()

    @view
    def wrong(ctx: ViewContext) -> list[player]:  # type: ignore[valid-type]
        return [1, 2]

    with pytest.raises(TypeError, match=r"must return Player rows"):
        _registry.call_view(0, False, SENDER, ())
