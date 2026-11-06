from stdb_module import ReducerContext, log, reducer, table, u32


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
