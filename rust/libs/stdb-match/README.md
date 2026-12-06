# stdb-match

Lobbies, match lifecycle, turn deadlines and reconnect grace for SpacetimeDB modules. The crate owns the match rows and
the state machine. Your module owns the game: its tables keyed by `match_id`, what a turn does and when the game is over.

```toml
[dependencies]
stdb-match = "0.4.0"
stdb-signal = "0.4.0"
```

The crate ships no client reducers, like the other crates here: your reducers authorize the caller and call
`ctx.matches()`. Players are passed explicitly, so generated or bot identities need no special path.

```rust
use stdb_match::{MatchExt, MatchRulesV1, SeatOrder, VisibilityV1};

#[reducer]
fn create_duel(ctx: &ReducerContext) -> DbResult<()> {
    let mut rules = MatchRulesV1::new("duel", 2);
    rules.turn_based = true;
    rules.turn_seconds = Some(30);
    rules.miss_limit = Some(3);
    rules.reconnect_grace_seconds = 60;
    ctx.matches().create(ctx.sender(), rules, VisibilityV1::Public)?;
    Ok(())
}

#[reducer]
fn start_duel(ctx: &ReducerContext) -> DbResult<()> {
    ctx.matches().start(ctx.sender(), SeatOrder::Shuffled)
}
```

## Rules

`MatchRulesV1` is data, not a trait, because a scheduled reducer cannot call your generics and each mode needs its own
values. It is copied into the match row.

| Field | Meaning |
|---|---|
| `mode` | Your key, 1 to 64 characters. Indexed for listing. |
| `capacity`, `min_players` | Seats, and how many players `start` needs. |
| `require_ready` | `start` needs every player to have called `set_ready(true)`. |
| `turn_based` | The match has a current turn that moves between seats. |
| `turn_seconds` | Seconds a turn lasts. `None` is an untimed turn. |
| `miss_limit`, `miss_policy` | Consecutive missed turns before the policy applies: `Forfeit` (default, the match goes on) or `EndMatch`. |
| `reconnect_grace_seconds` | How long a disconnected player keeps their seat. `0` forfeits at the last disconnect. |
| `end_below_active` | The match ends when the players still in it drop below this. |

`MatchRulesV1::new(mode, capacity)` fills in defaults, and `create` validates the rules.

## Calls

| Phase | Calls |
|---|---|
| Lobby | `create`, `join`, `join_by_code`, `leave`, `kick`, `set_ready`, `start` |
| In progress | `end_turn`, `skip_turn`, `forfeit`, `leave`, `finish`, `abort` |
| Lifecycle | `on_connect`, `on_disconnect` |
| Housekeeping | `prune_ended`, and the pure `rank_by_score` |

- A player is in at most one open or in-progress match. `create` and every join return `E409` while the player is in one.
- `private` lobbies get an 8-character join code drawn from `ctx.rng()`. The RNG is seeded from the timestamp, so a code
  is an unlisted link, not access control.
- The host migrates to the longest-present player when the host leaves.
- `finish(match_id, Ranking::Scores(..) | Ranking::Placements(..))` is idempotent: only the first call writes results and
  defers the end event. Players who left or forfeited rank after the others.
- When the players still in the match drop below `end_below_active`, or the miss policy is `EndMatch`, the crate ends the
  match itself. The remaining players share placement 1 and win, and the others rank by when they left, later is better.
  Call `finish` with scores from your own reducer before that if you want score-based results.
- Ended matches and their participants stay, as the results, until your module calls `prune_ended(before, limit)`.
- Errors come from `stdb-error`: `E404` for a missing match or participant, `E409` for a wrong state, a full match or a
  turn that is not the caller's, `E403` for a non-member or non-host, `E418` for bad rules or a bad code. Messages name
  the match id and state, for example `E409: match 42 is InProgress, expected Open`.

## Connections

SpacetimeDB allows one `client_connected` and one `client_disconnected` reducer per module, so call the crate from yours:

```rust
#[reducer(client_connected)]
fn client_connected(ctx: &ReducerContext) -> DbResult<()> {
    ctx.matches().on_connect()
}

#[reducer(client_disconnected)]
fn client_disconnected(ctx: &ReducerContext) -> DbResult<()> {
    ctx.matches().on_disconnect()
}
```

The crate keeps one presence row per live connection, and a player is online while any row remains. A second tab, or a
new connection that lands before the old one drops, never marks the player disconnected. When the last connection goes:

- a lobby player leaves the lobby;
- an in-progress player is `Disconnected` and keeps the seat for `reconnect_grace_seconds`, then forfeits, unless a new
  connection restored them first. With a grace of `0` they forfeit at once.

Every connection counts, including the short one a CLI or HTTP call opens, so a player needs a live connection to stay in
a lobby.

## Events

Every call that changes a match defers one `MatchEventV1` to your `stdb-signal` route, after the transition commits. The
handler runs in its own transaction, so a failing handler cannot roll back or stall a match.

```rust
stdb_signal::dispatcher!(route);

fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
    if let Some(event) = dispatch.deferred::<MatchEventV1>()? {
        return on_match_event(ctx, &event);
    }
    Ok(())
}
```

- The event carries `match_id`, a per-match `seq` and the ordered `changes`: `Joined`, `Left`, `Started`, `Disconnected`,
  `Reconnected`, `Forfeited`, `TurnChanged`, `TurnTimedOut` and `Ended`.
- The match rows are the source of truth, and the event is only a notification. A deferred row is not retried when its
  handler fails, and due rows run in no guaranteed order. Make the handler idempotent, use `seq` to tell which event is
  newer, and rebuild what you missed from the rows. Ended matches stay until pruned, so you can sweep "ended and not yet
  rewarded" with your own marker.
- Anything that must be atomic with the call, do from the return value of the call you made yourself.

## Tables, reducers and views

Everything is private except the views. Clients read through views and never write.

| Name | Kind | Purpose |
|---|---|---|
| `stdb_match_v1` | private table | the lobby or match, its rules, state and join code |
| `stdb_match_participant_v1` | private table | seats, status, misses, and results once ended |
| `stdb_match_presence_v1` | private table | one row per live connection |
| `stdb_match_membership_v1` | private table | the match a player is in, or was in last |
| `stdb_match_turn_v1` | private table | the current turn of a turn-based match |
| `stdb_match_code_v1` | private table | join codes of open private matches |
| `stdb_match_oneshot_deadline_v1` | private scheduled table | turn and reconnect deadlines |
| `stdb_match_oneshot_deadline_scheduled_v1` | scheduled reducer | applies a deadline if it is still current, otherwise does nothing |
| `vw_stdb_match_my_match_v1` | view | the caller's match, with its join code |
| `vw_stdb_match_my_participants_v1` | view | the seats of the caller's match |
| `vw_stdb_match_my_turn_v1` | view | the turn of the caller's match |
| `vw_stdb_match_open_v1` | view | public open matches, never with a join code |

The views are procedural: a membership point read, then the match by primary key, and one single-column index lookup for
the seats. They stay on key-level point reads. The open listing is an `AnonymousViewContext` view, so it is computed once
for every subscriber.

A deadline row is deleted by the scheduler before its reducer runs and is not retried, so the reducer checks that the row
is still current and returns `Ok(())` otherwise: a turn deadline needs the same turn number, and a grace deadline needs
the player still `Disconnected` with the same disconnect count.
