"""Tables and reducers registered by decorators, and the entry points the runtime calls."""

from stdb_module._compat import Any, Callable, TypeVar, dataclass_transform, overload
from stdb_module._context import ReducerContext
from stdb_module._types import Descriptor, describe_type

Cls = TypeVar("Cls")
Fn = TypeVar("Fn")


class _Table:
    def __init__(self, name: str, public: bool, cls: Any, columns: list[tuple[str, Descriptor]]) -> None:
        self.name = name
        self.public = public
        self.cls = cls
        self.columns = columns


class _Reducer:
    def __init__(self, name: str, fn: Any, params: list[tuple[str, Descriptor]]) -> None:
        self.name = name
        self.fn = fn
        self.params = params


_tables: list[_Table] = []
_reducers: list[_Reducer] = []


def _reset() -> None:
    """Forget everything registered. For tests only."""
    del _tables[:]
    del _reducers[:]


def _install_row_methods(cls: Any, fields: tuple[str, ...]) -> None:
    def init(self: Any, *args: Any, **kwargs: Any) -> None:
        if len(args) > len(fields):
            raise TypeError(f"{cls.__name__} takes {len(fields)} columns, got {len(args)}")
        values = dict(zip(fields, args, strict=False))
        for key, value in kwargs.items():
            if key not in fields:
                raise TypeError(f"{cls.__name__} has no column {key!r}")
            if key in values:
                raise TypeError(f"{cls.__name__} got multiple values for column {key!r}")
            values[key] = value
        missing = [field for field in fields if field not in values]
        if missing:
            raise TypeError(f"{cls.__name__} is missing columns {missing}")
        for field in fields:
            setattr(self, field, values[field])

    def values(self: Any) -> tuple[Any, ...]:
        return tuple(getattr(self, field) for field in fields)

    def equals(self: Any, other: object) -> bool:
        return type(other) is cls and values(self) == values(other)

    def text(self: Any) -> str:
        columns = ", ".join(f"{field}={getattr(self, field)!r}" for field in fields)
        return f"{cls.__name__}({columns})"

    cls.__init__ = init
    cls._values = values
    cls._from_values = classmethod(lambda klass, row: klass(*row))
    cls.__eq__ = equals
    cls.__hash__ = None
    cls.__repr__ = text


@dataclass_transform()
def table(*, name: str, public: bool = False) -> "Callable[[type[Cls]], type[Cls]]":
    """Register a class as a table. Its annotations are the columns, in order.

    The class gets keyword and positional constructors, equality and a repr.
    """

    def register(cls: type[Cls]) -> type[Cls]:
        if any(existing.name == name for existing in _tables):
            raise ValueError(f"table {name!r} is already registered")
        annotations = cls.__annotations__
        if not annotations:
            raise TypeError(f"table {name!r}: class {cls.__name__} has no annotated columns")
        columns = [
            (field, describe_type(annotation, f"table {name!r} column {field!r}")) for field, annotation in annotations.items()
        ]
        _install_row_methods(cls, tuple(field for field, _ in columns))
        _tables.append(_Table(name, public, cls, columns))
        return cls

    return register


def _register_reducer(fn: Any, name: str | None) -> Any:
    reducer_name = name or fn.__name__
    if any(existing.name == reducer_name for existing in _reducers):
        raise ValueError(f"reducer {reducer_name!r} is already registered")
    code = fn.__code__
    if code.co_argcount < 1:
        raise TypeError(f"reducer {reducer_name!r} must take a ReducerContext as its first parameter")
    annotations = fn.__annotations__
    params = []
    for param in code.co_varnames[1 : code.co_argcount]:
        if param not in annotations:
            raise TypeError(f"reducer {reducer_name!r}: parameter {param!r} needs a type annotation")
        params.append((param, describe_type(annotations[param], f"reducer {reducer_name!r} parameter {param!r}")))
    _reducers.append(_Reducer(reducer_name, fn, params))
    return fn


@overload
def reducer(fn: Fn) -> Fn: ...
@overload
def reducer(*, name: str | None = None) -> "Callable[[Fn], Fn]": ...
def reducer(fn: Any = None, *, name: str | None = None) -> Any:
    """Register a function as a reducer. Its first parameter is the `ReducerContext`.

    The other parameters need annotations, they become the reducer arguments. Use it bare (`@reducer`)
    or with a name (`@reducer(name="add_player")`).
    """
    if fn is not None:
        return _register_reducer(fn, name)
    return lambda target: _register_reducer(target, name)


def describe() -> tuple[list[Any], list[Any]]:
    """The schema in the form the runtime reads: plain tuples and lists."""
    tables = [(t.name, t.public, list(t.columns)) for t in _tables]
    reducers = [(r.name, list(r.params)) for r in _reducers]
    return tables, reducers


def call_reducer(
    reducer_id: int, sender: bytes, connection_id: bytes | None, timestamp_micros: int, args: tuple[Any, ...]
) -> None:
    reducer_def = _reducers[reducer_id]
    ctx = ReducerContext(_tables, sender, connection_id, timestamp_micros)
    reducer_def.fn(ctx, *args)
