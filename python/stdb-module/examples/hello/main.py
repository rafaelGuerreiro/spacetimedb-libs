import json
import re

from stdb_module import (
    AnonymousViewContext,
    Identity,
    ReducerContext,
    ScheduleAt,
    TimeDuration,
    ViewContext,
    column,
    index,
    log,
    reducer,
    table,
    u32,
    u64,
    view,
)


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


@table(name="visit", public=True)
class Visit:
    who: Identity = column(primary_key=True)
    count: u32


@reducer(lifecycle="init")
def on_init(ctx: ReducerContext) -> None:
    log.info(f"module initialized by {ctx.sender.hex()[:8]}")


@reducer(lifecycle="client_connected")
def on_connect(ctx: ReducerContext) -> None:
    visit = ctx.db.visit.who.find(ctx.sender)
    if visit is None:
        ctx.db.visit.insert(Visit(ctx.sender, 1))
    else:
        visit.count += 1
        ctx.db.visit.who.update(visit)
    log.info(f"connected {ctx.sender.hex()[:8]} connection={ctx.connection_id is not None}")


@reducer(lifecycle="client_disconnected")
def on_disconnect(ctx: ReducerContext) -> None:
    log.info(f"disconnected {ctx.sender.hex()[:8]}")


@table(name="reminder", schedule="send_reminder")
class Reminder:
    scheduled_id: u64 = column(primary_key=True, auto_inc=True)
    scheduled_at: ScheduleAt
    text: str


@reducer
def remind_me(ctx: ReducerContext, text: str, seconds: u32) -> None:
    when = ScheduleAt.at(ctx.timestamp + TimeDuration.from_seconds(seconds))
    ctx.db.reminder.insert(Reminder(0, when, text))


@reducer
def send_reminder(ctx: ReducerContext, row: Reminder) -> None:
    log.info(f"reminder fired: {row.text} (id {row.scheduled_id})")


@reducer
def drop_item(ctx: ReducerContext, sku: str) -> None:
    item = ctx.db.item.sku.find(sku)
    if item is not None:
        log.info(f"delete exact row: {ctx.db.item.delete(item)}, by key again: {ctx.db.item.sku.delete(sku)}")


@reducer
def stdlib_demo(ctx: ReducerContext, text: str) -> None:
    words = re.findall(r"[a-z]+", text.lower())
    print(json.dumps({"words": words, "count": len(words)}, sort_keys=True))


@view(anonymous=True)
def stocked_items(ctx: AnonymousViewContext) -> list[Item]:
    return [item for item in ctx.db.item.iter() if item.qty > 0]


@view
def my_visit(ctx: ViewContext) -> Visit | None:
    visit: Visit | None = ctx.db.visit.who.find(ctx.sender)
    return visit
