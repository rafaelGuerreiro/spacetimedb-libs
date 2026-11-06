import pytest

from stdb_module import f32, i64, u8, u32, u64
from stdb_module._types import describe_type


def test_plain_python_types() -> None:
    assert describe_type(bool, "x") == "bool"
    assert describe_type(str, "x") == "string"
    assert describe_type(float, "x") == "f64"


def test_sized_numbers_keep_their_width() -> None:
    assert [describe_type(t, "x") for t in (u8, u32, u64, i64, f32)] == ["u8", "u32", "u64", "i64", "f32"]


def test_list_and_option_nest() -> None:
    assert describe_type(list[u32], "x") == ("array", "u32")
    assert describe_type(str | None, "x") == ("option", "string")
    assert describe_type(list[str | None], "x") == ("array", ("option", "string"))


def test_bare_int_is_rejected_because_it_has_no_width() -> None:
    with pytest.raises(TypeError, match=r"column 'age'.*u8, u16"):
        describe_type(int, "column 'age'")


def test_unsupported_union_is_rejected() -> None:
    with pytest.raises(TypeError, match=r"only `T \| None`"):
        describe_type(str | bytes, "x")


def test_unsupported_type_names_the_field() -> None:
    with pytest.raises(TypeError, match=r"field 'tags'.*dict"):
        describe_type(dict, "field 'tags'")
