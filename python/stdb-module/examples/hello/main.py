from stdb_module import ReducerContext, column, index, log, reducer, table, u32, u64


@table(name="player", public=True)
class Player:
    id: u32
    name: str
    nickname: str | None
    tags: list[str]


@table(name="roll")
class Roll:
    value: u32


@reducer
def add_player(ctx: ReducerContext, id: u32, name: str, nickname: str | None, tags: list[str]) -> None:
    log.info(f"add_player {id} from {ctx.sender.hex()[:8]}")
    ctx.db.player.insert(Player(id=id, name=name, nickname=nickname, tags=tags))


@reducer
def roll_die(ctx: ReducerContext, sides: u32) -> None:
    ctx.db.roll.insert(Roll(value=ctx.rng.randrange(sides) + 1))


@reducer
def fail(ctx: ReducerContext, reason: str) -> None:
    raise ValueError(reason)


@reducer
def list_players(ctx: ReducerContext) -> None:
    for player in ctx.db.player.iter():
        log.info(player)


@reducer
def fingerprint(ctx: ReducerContext) -> None:
    # Must print the same on every instance of the module: hashing and set order cannot depend on a random seed.
    log.info(f"fingerprint hash={hash('abc')} set={list({'a', 'b', 'c', 'd', 'e'})} ts={ctx.timestamp_micros}")


@table(name="item", public=True, indexes=[index("owner", "kind", name="by_owner_kind")])
class Item:
    id: u64 = column(primary_key=True, auto_inc=True)
    sku: str = column(unique=True)
    owner: u32 = column(index=True)
    kind: str
    qty: u32


@reducer
def add_item(ctx: ReducerContext, sku: str, owner: u32, kind: str, qty: u32) -> None:
    stored = ctx.db.item.insert(Item(0, sku, owner, kind, qty))
    log.info(f"added {stored}")


@reducer
def restock(ctx: ReducerContext, sku: str, qty: u32) -> None:
    item = ctx.db.item.sku.find(sku)
    if item is None:
        raise ValueError(f"no item with sku {sku}")
    item.qty += qty
    log.info(f"restocked {ctx.db.item.id.update(item)}")


@reducer
def remove_owner(ctx: ReducerContext, owner: u32) -> None:
    log.info(f"removed {ctx.db.item.owner.delete(owner)} items, {ctx.db.item.count()} left")


@reducer
def report(ctx: ReducerContext, owner: u32, kind: str) -> None:
    matching = [item.sku for item in ctx.db.item.by_owner_kind.filter(owner, kind)]
    log.info(f"report owner={owner} kind={kind} skus={matching} count={ctx.db.item.count()}")
