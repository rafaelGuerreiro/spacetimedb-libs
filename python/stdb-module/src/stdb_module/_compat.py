"""Typing names that exist for type checkers but not inside the wasm interpreter.

The wasm interpreter has no standard library, so `typing` cannot be imported at runtime. Type checkers see
the real `typing` names. At runtime these are stand-ins that only need to survive being evaluated in
annotations and base class lists. Use string annotations for anything fancier, for example `"Callable[[T], T]"`.
"""

# `typing.TYPE_CHECKING` without importing `typing`.
TYPE_CHECKING = False

if TYPE_CHECKING:
    from collections.abc import Callable
    from typing import Any, Generic, TypeVar, dataclass_transform, overload
else:
    Any = object
    Callable = object

    class Generic:
        def __class_getitem__(cls, item):
            return cls

    def TypeVar(name):  # noqa: N802
        return name

    def overload(fn):
        return None

    def dataclass_transform(**kwargs):
        return lambda target: target


__all__ = ["TYPE_CHECKING", "Any", "Callable", "Generic", "TypeVar", "dataclass_transform", "overload"]
