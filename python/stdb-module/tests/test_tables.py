import pytest

from stdb_module import ReducerContext, _registry, column, index, table, u32

from .conftest import FakeHost

SENDER = bytes(range(32))


def _ctx() -> ReducerContext:
    return ReducerContext(_registry._tables, SENDER, None, 0)


def _define_user() -> type:
    @table(name="user", indexes=[index("team", "level", name="by_team_level")])
    class User:
        id: u32 = column(primary_key=True, auto_inc=True)
        email: str = column(unique=True)
        team: u32 = column(index=True)
        level: u32

    return User


def test_describe_reports_keys_and_indexes(host: FakeHost) -> None:
    _define_user()

    (described,), _, _ = _registry.describe()

    assert described["primary_key"] == "id"
    assert described["auto_inc"] == ["id"]
    assert described["indexes"] == [
        ("id", ["id"], True),
        ("email", ["email"], True),
        ("team", ["team"], False),
        ("by_team_level", ["team", "level"], False),
    ]


def test_column_options_do_not_leak_into_the_class(host: FakeHost) -> None:
    user = _define_user()

    assert not hasattr(user, "id")


def test_insert_returns_the_row_with_generated_values(host: FakeHost) -> None:
    user = _define_user()

    stored = _ctx().db.user.insert(user(0, "a@x", 1, 5))

    assert stored == user(1, "a@x", 1, 5)


def test_unique_find_update_and_delete(host: FakeHost) -> None:
    user = _define_user()
    db = _ctx().db
    db.user.insert(user(0, "a@x", 1, 5))

    assert db.user.email.find("a@x") == user(1, "a@x", 1, 5)
    assert db.user.email.find("nobody") is None
    assert db.user.id.update(user(1, "a@x", 1, 6)).level == 6
    assert db.user.id.delete(1) is True
    assert db.user.id.delete(1) is False
    assert db.user.count() == 0


def test_unique_violation_surfaces_from_the_host(host: FakeHost) -> None:
    user = _define_user()
    db = _ctx().db
    db.user.insert(user(0, "a@x", 1, 5))

    with pytest.raises(RuntimeError, match="unique constraint"):
        db.user.insert(user(0, "a@x", 2, 7))


def test_btree_filter_and_delete_by_key(host: FakeHost) -> None:
    user = _define_user()
    db = _ctx().db
    for email, team, level in [("a", 1, 5), ("b", 1, 6), ("c", 2, 5)]:
        db.user.insert(user(0, email, team, level))

    assert [u.email for u in db.user.team.filter(1)] == ["a", "b"]
    assert [u.email for u in db.user.by_team_level.filter(1, 6)] == ["b"]
    assert db.user.team.delete(1) == 2
    assert [u.email for u in db.user.iter()] == ["c"]


def test_delete_exact_row(host: FakeHost) -> None:
    user = _define_user()
    db = _ctx().db
    stored = db.user.insert(user(0, "a", 1, 5))

    assert db.user.delete(stored) is True
    assert db.user.delete(stored) is False


def test_two_primary_keys_are_rejected(host: FakeHost) -> None:
    with pytest.raises(ValueError, match="2 primary keys"):

        @table(name="bad")
        class Bad:
            a: u32 = column(primary_key=True)
            b: u32 = column(primary_key=True)


def test_auto_inc_needs_a_unique_column(host: FakeHost) -> None:
    with pytest.raises(ValueError, match="auto_inc needs"):
        column(auto_inc=True)


def test_index_over_unknown_column_is_rejected(host: FakeHost) -> None:
    with pytest.raises(ValueError, match="unknown column 'nope'"):

        @table(name="bad", indexes=[index("nope", name="by_nope")])
        class Bad:
            a: u32


def test_index_name_cannot_shadow_table_methods(host: FakeHost) -> None:
    with pytest.raises(ValueError, match="taken or reserved"):

        @table(name="bad", indexes=[index("a", name="insert")])
        class Bad:
            a: u32


def test_defaults_are_rejected(host: FakeHost) -> None:
    with pytest.raises(TypeError, match="defaults are not supported"):

        @table(name="bad")
        class Bad:
            a: u32 = 5
