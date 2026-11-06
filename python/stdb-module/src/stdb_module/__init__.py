"""Write SpacetimeDB 2.x backend modules in Python.

```python
from stdb_module import ReducerContext, reducer, table, u32


@table(name="player", public=True)
class Player:
    id: u32
    name: str


@reducer
def add_player(ctx: ReducerContext, id: u32, name: str) -> None:
    ctx.db.player.insert(Player(id=id, name=name))
```
"""

from stdb_module._context import AnonymousViewContext, ReducerContext, Rng, ViewContext
from stdb_module._log import log
from stdb_module._registry import column, index, reducer, table, view
from stdb_module._types import f32, i8, i16, i32, i64, u8, u16, u32, u64
from stdb_module._values import ConnectionId, Identity, ScheduleAt, TimeDuration, Timestamp

__all__ = [
    "AnonymousViewContext",
    "ConnectionId",
    "Identity",
    "ReducerContext",
    "Rng",
    "ScheduleAt",
    "TimeDuration",
    "Timestamp",
    "ViewContext",
    "column",
    "f32",
    "i8",
    "i16",
    "i32",
    "i64",
    "index",
    "log",
    "reducer",
    "table",
    "u8",
    "u16",
    "u32",
    "u64",
    "view",
]
