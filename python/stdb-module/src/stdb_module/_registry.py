"""Tables and reducers registered by decorators, and the entry points the runtime calls."""

from stdb_module._codec import _row_classes, from_raw, to_raw
from stdb_module._compat import Any, Callable, TypeVar, dataclass_transform, overload
from stdb_module._context import AnonymousViewContext, ReducerContext, ViewContext
from stdb_module._types import Descriptor, describe_type

Cls = TypeVar("Cls")
Fn = TypeVar("Fn")


class _Column:
    """Options of one column, set with `column(...)` as the class attribute of a table field."""

    def __init__(self, primary_key: bool, unique: bool, index: bool, auto_inc: bool) -> None:
        self.primary_key = primary_key
        self.unique = unique
        self.index = index
        self.auto_inc = auto_inc


class _Index:
    """A btree index. Unique ones also reject duplicates, and give `find` / `update`."""

    def __init__(self, accessor: str, columns: tuple[str, ...], unique: bool) -> None:
        self.accessor = accessor
        self.columns = columns
        self.unique = unique


class _Table:
    def __init__(self, name: str, public: bool, cls: Any, columns: list[tuple[str, Descriptor]]) -> None:
        self.name = name
        self.public = public
        self.cls = cls
        self.columns = columns
        self.primary_key: str | None = None
        self.auto_inc: list[str] = []
        self.indexes: list[_Index] = []
        self.schedule: str | None = None


class _Reducer:
    def __init__(self, name: str, fn: Any, params: list[tuple[str, Descriptor]], lifecycle: str | None) -> None:
        self.name = name
        self.fn = fn
        self.params = params
        self.lifecycle = lifecycle


class _View:
    def __init__(self, name: str, fn: Any, params: list[tuple[str, Descriptor]], returns: Descriptor, anonymous: bool) -> None:
        self.name = name
        self.fn = fn
        self.params = params
        self.returns = returns
        self.anonymous = anonymous


_tables: list[_Table] = []
_reducers: list[_Reducer] = []
_views: list[_View] = []


def _reset() -> None:
    """Forget everything registered. For tests only."""
    del _tables[:]
    del _reducers[:]
    del _views[:]
    _row_classes.clear()


def column(*, primary_key: bool = False, unique: bool = False, index: bool = False, auto_inc: bool = False) -> Any:
    """Options for a table column: `id: u32 = column(primary_key=True, auto_inc=True)`.

    A primary key is unique. `auto_inc` fills the column on insert when you pass 0. `index` adds a btree index
    that you query with `ctx.db.<table>.<column>.filter(value)`. A unique column is queried with `find`.
    """
    if auto_inc and not (primary_key or unique):
        raise ValueError("auto_inc needs primary_key=True or unique=True")
    return _Column(primary_key, unique or primary_key, index, auto_inc)


def index(*columns: str, name: str) -> "_Index":
    """A btree index over several columns, for `@table(indexes=[index("a", "b", name="by_a_b")])`."""
    if not columns:
        raise ValueError(f"index {name!r} needs at least one column")
    return _Index(name, columns, unique=False)


def _install_row_methods(cls: Any, columns: list[tuple[str, Descriptor]]) -> None:
    fields = tuple(field for field, _ in columns)
    descriptors = [desc for _, desc in columns]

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
        return tuple(to_raw(desc, getattr(self, field)) for field, desc in columns)

    def from_values(klass: Any, row: tuple[Any, ...]) -> Any:
        return klass(*(from_raw(desc, value) for desc, value in zip(descriptors, row, strict=True)))

    def equals(self: Any, other: object) -> bool:
        return type(other) is cls and values(self) == values(other)

    def text(self: Any) -> str:
        columns = ", ".join(f"{field}={getattr(self, field)!r}" for field in fields)
        return f"{cls.__name__}({columns})"

    cls.__init__ = init
    cls._values = values
    cls._from_values = classmethod(from_values)
    cls.__eq__ = equals
    cls.__hash__ = None
    cls.__repr__ = text


_RESERVED_ACCESSORS = ("insert", "iter", "count", "delete")


def _collect_column_options(cls: Any, table_name: str, fields: tuple[str, ...]) -> dict[str, _Column]:
    options = {}
    for field in fields:
        value = cls.__dict__.get(field)
        if isinstance(value, _Column):
            options[field] = value
            # The options are table metadata. Leaving them as class attributes would look like defaults.
            delattr(cls, field)
        elif value is not None:
            raise TypeError(f"table {table_name!r} column {field!r}: defaults are not supported, pass the value on insert")
    return options


def _build_indexes(table_name: str, fields: tuple[str, ...], options: dict[str, _Column], extra: Any) -> list[_Index]:
    indexes = [_Index(field, (field,), True) for field in fields if field in options and options[field].unique]
    indexes += [
        _Index(field, (field,), False)
        for field in fields
        if field in options and options[field].index and not options[field].unique
    ]
    indexes += list(extra)
    seen = set()
    for index_def in indexes:
        for col in index_def.columns:
            if col not in fields:
                raise ValueError(f"table {table_name!r} index {index_def.accessor!r}: unknown column {col!r}")
        if index_def.accessor in seen or index_def.accessor in _RESERVED_ACCESSORS:
            raise ValueError(f"table {table_name!r}: index name {index_def.accessor!r} is taken or reserved")
        seen.add(index_def.accessor)
    return indexes


@dataclass_transform(field_specifiers=(column,))
def table(
    *, name: str, public: bool = False, indexes: Any = (), schedule: str | None = None
) -> "Callable[[type[Cls]], type[Cls]]":
    """Register a class as a table. Its annotations are the columns, in order.

    The class gets keyword and positional constructors, equality and a repr. Use `column(...)` for keys and
    single-column indexes, and `indexes=[index(...)]` for indexes over several columns.

    `schedule="reducer_name"` makes a scheduled table: insert a row to run that reducer later. The table needs
    `scheduled_id: u64 = column(primary_key=True, auto_inc=True)` and `scheduled_at: ScheduleAt`, and the reducer
    takes one parameter, a row of this table.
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
        fields = tuple(field for field, _ in columns)
        options = _collect_column_options(cls, name, fields)
        primary_keys = [field for field, option in options.items() if option.primary_key]
        if len(primary_keys) > 1:
            raise ValueError(f"table {name!r} has {len(primary_keys)} primary keys {primary_keys}, only one is supported")
        _install_row_methods(cls, columns)
        row_class: Any = cls
        row_class.__stdb_table__ = name
        _row_classes[name] = cls
        registered = _Table(name, public, cls, columns)
        registered.schedule = schedule
        registered.primary_key = primary_keys[0] if primary_keys else None
        registered.auto_inc = [field for field, option in options.items() if option.auto_inc]
        registered.indexes = _build_indexes(name, fields, options, indexes)
        if schedule is not None:
            _check_schedule_columns(name, registered)
        _tables.append(registered)
        return cls

    return register


def _check_schedule_columns(table_name: str, registered: _Table) -> None:
    columns = dict(registered.columns)
    if columns.get("scheduled_at") != "schedule_at":
        raise TypeError(f"scheduled table {table_name!r} needs a column `scheduled_at: ScheduleAt`")
    if registered.primary_key != "scheduled_id" or columns.get("scheduled_id") != "u64":
        raise TypeError(f"scheduled table {table_name!r} needs `scheduled_id: u64 = column(primary_key=True, auto_inc=True)`")
    if "scheduled_id" not in registered.auto_inc:
        raise TypeError(f"scheduled table {table_name!r}: scheduled_id must be auto_inc")


_LIFECYCLES = ("init", "client_connected", "client_disconnected")


def _register_reducer(fn: Any, name: str | None, lifecycle: str | None) -> Any:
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
    if lifecycle is not None:
        if lifecycle not in _LIFECYCLES:
            raise ValueError(f"reducer {reducer_name!r}: lifecycle must be one of {_LIFECYCLES}, got {lifecycle!r}")
        if params:
            raise TypeError(f"lifecycle reducer {reducer_name!r} takes only the ReducerContext, got {len(params)} more")
        if any(existing.lifecycle == lifecycle for existing in _reducers):
            raise ValueError(f"lifecycle {lifecycle!r} already has a reducer")
    _reducers.append(_Reducer(reducer_name, fn, params, lifecycle))
    return fn


@overload
def reducer(fn: Fn) -> Fn: ...
@overload
def reducer(*, name: str | None = None, lifecycle: str | None = None) -> "Callable[[Fn], Fn]": ...
def reducer(fn: Any = None, *, name: str | None = None, lifecycle: str | None = None) -> Any:
    """Register a function as a reducer. Its first parameter is the `ReducerContext`.

    The other parameters need annotations, they become the reducer arguments. Use it bare (`@reducer`)
    or with a name (`@reducer(name="add_player")`).

    `lifecycle` makes it run on a database event instead: `"init"` (first publish), `"client_connected"` or
    `"client_disconnected"`. Lifecycle reducers take only the context. Raising in `client_connected` rejects the
    connection.
    """
    if fn is not None:
        return _register_reducer(fn, name, lifecycle)
    return lambda target: _register_reducer(target, name, lifecycle)


def _register_view(fn: Any, name: str | None, anonymous: bool) -> Any:
    view_name = name or fn.__name__
    if any(existing.name == view_name for existing in _views):
        raise ValueError(f"view {view_name!r} is already registered")
    code = fn.__code__
    if code.co_argcount < 1:
        raise TypeError(f"view {view_name!r} must take a ViewContext as its first parameter")
    annotations = fn.__annotations__
    params = []
    for param in code.co_varnames[1 : code.co_argcount]:
        if param not in annotations:
            raise TypeError(f"view {view_name!r}: parameter {param!r} needs a type annotation")
        params.append((param, describe_type(annotations[param], f"view {view_name!r} parameter {param!r}")))
    if "return" not in annotations:
        raise TypeError(f"view {view_name!r} needs a return annotation: list[Row] or Row | None, where Row is a table class")
    returns = describe_type(annotations["return"], f"view {view_name!r} return type")
    if not (isinstance(returns, tuple) and returns[0] in ("array", "option") and returns[1][0] == "row"):
        raise TypeError(f"view {view_name!r} must return list[Row] or Row | None, where Row is a table class")
    _views.append(_View(view_name, fn, params, returns, anonymous))
    return fn


@overload
def view(fn: Fn) -> Fn: ...
@overload
def view(*, name: str | None = None, anonymous: bool = False) -> "Callable[[Fn], Fn]": ...
def view(fn: Any = None, *, name: str | None = None, anonymous: bool = False) -> Any:
    """Register a function as a view: a read-only query that clients can subscribe to.

    The first parameter is a `ViewContext` (or an `AnonymousViewContext` with `anonymous=True`). Return
    `list[Row]` or `Row | None`, where `Row` is a table class. Views are public.
    """
    if fn is not None:
        return _register_view(fn, name, anonymous)
    return lambda target: _register_view(target, name, anonymous)


def _check_schedules() -> None:
    for t in _tables:
        if t.schedule is None:
            continue
        target = next((r for r in _reducers if r.name == t.schedule), None)
        if target is None:
            raise ValueError(f"table {t.name!r} schedules reducer {t.schedule!r}, but no such reducer is registered")
        if [desc for _, desc in target.params] != [("row", t.name)]:
            raise TypeError(
                f"scheduled reducer {t.schedule!r} must take exactly one parameter, a row of table {t.name!r} "
                f"(annotate it with the table class)"
            )


def describe() -> tuple[list[Any], list[Any], list[Any]]:
    """The schema in the form the runtime reads: plain dicts, tuples and lists."""
    _check_schedules()
    tables = [
        {
            "name": t.name,
            "public": t.public,
            "columns": list(t.columns),
            "primary_key": t.primary_key,
            "auto_inc": list(t.auto_inc),
            "indexes": [(i.accessor, list(i.columns), i.unique) for i in t.indexes],
            "schedule": ("scheduled_at", t.schedule) if t.schedule is not None else None,
        }
        for t in _tables
    ]
    reducers = [(r.name, list(r.params), r.lifecycle) for r in _reducers]
    return tables, reducers, _described_views()


def _described_views() -> list[Any]:
    """Views as `(name, params, returns, anonymous, index)`. The index counts separately for each kind."""
    counters = {False: 0, True: 0}
    described = []
    for v in _views:
        described.append((v.name, list(v.params), v.returns, v.anonymous, counters[v.anonymous]))
        counters[v.anonymous] += 1
    return described


def call_reducer(
    reducer_id: int, sender: bytes, connection_id: bytes | None, timestamp_micros: int, args: tuple[Any, ...]
) -> None:
    reducer_def = _reducers[reducer_id]
    ctx = ReducerContext(_tables, sender, connection_id, timestamp_micros)
    if any(t.schedule == reducer_def.name for t in _tables) and ctx.sender != ctx.module_identity:
        # Clients can call any reducer by name, so a scheduled one has to check who is calling.
        raise PermissionError(f"reducer {reducer_def.name!r} is scheduled and can only be run by the database itself")
    values = [from_raw(desc, value) for (_, desc), value in zip(reducer_def.params, args, strict=True)]
    reducer_def.fn(ctx, *values)


def call_view(view_id: int, anonymous: bool, sender: bytes | None, args: tuple[Any, ...]) -> list[tuple[Any, ...]]:
    """Run a view and return its rows as raw tuples. `view_id` counts within caller-specific or anonymous views."""
    view_def = [v for v in _views if v.anonymous == anonymous][view_id]
    values = [from_raw(desc, value) for (_, desc), value in zip(view_def.params, args, strict=True)]
    if anonymous:
        result = view_def.fn(AnonymousViewContext(_tables), *values)
    else:
        assert sender is not None
        result = view_def.fn(ViewContext(_tables, sender), *values)
    rows = [] if result is None else (result if view_def.returns[0] == "array" else [result])
    row_class = _row_classes[view_def.returns[1][1]]
    for row in rows:
        if type(row) is not row_class:
            raise TypeError(f"view {view_def.name!r} must return {row_class.__name__} rows, got {type(row).__name__}")
    return [row._values() for row in rows]
