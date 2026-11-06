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

from stdb_module._context import Identity, ReducerContext, Rng
from stdb_module._log import log
from stdb_module._registry import column, index, reducer, table
from stdb_module._types import f32, i8, i16, i32, i64, u8, u16, u32, u64

__all__ = [
    "Identity",
    "ReducerContext",
    "Rng",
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
]
