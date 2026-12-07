# stdb-match

Lobbies, match lifecycle, turn deadlines and reconnect grace for SpacetimeDB modules. The crate owns the match rows and
the state machine. Your module owns the game: its tables keyed by `match_id`, what a turn does and when the game is over.

```toml
[dependencies]
stdb-match = { git = "https://github.com/rafaelGuerreiro/spacetimedb-libs" }
stdb-signal = { git = "https://github.com/rafaelGuerreiro/spacetimedb-libs" }
```

`stdb-match` is not published yet, so depend on this repository until the release that includes it.

The crate ships no client reducers, like the other crates here: your reducers authorize the caller and call
`ctx.matches()`. Players are passed explicitly, so generated or bot identities need no special path.

```rust
use stdb_match::{MatchExt, MatchRulesV1, MissLimitV1, MissPolicyV1, SeatOrder, VisibilityV1};

#[reducer]
fn create_duel(ctx: &ReducerContext) -> DbResult<()> {
    let rules = MatchRulesV1 {
        mode: "duel".to_string(),
        capacity: 2,
        min_players: 2,
        require_ready: false,
        turn_based: true,
        turn_seconds: Some(30),
        miss_limit: Some(MissLimitV1 {
            count: 3,
            policy: MissPolicyV1::Forfeit,
        }),
        reconnect_grace_seconds: 60,
        end_below_active: 1,
    };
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
values. It is copied into the match row. It has no `Default` and no constructor: your module writes every field, so the
choice of what a missed-turn limit does is always yours.

| Field | Meaning |
|---|---|
| `mode` | Your key, 1 to 64 characters. Indexed for listing and queueing. |
| `capacity`, `min_players` | Seats, and how many players `start` needs. |
| `require_ready` | `start` needs every player to have called `set_ready(true)`. |
| `turn_based` | The match has a current turn that moves between seats. |
| `turn_seconds` | Seconds a turn lasts. `None` is an untimed turn. |
| `miss_limit` | `None` only counts misses. `Some(MissLimitV1 { count, policy })` applies `policy` after `count` consecutive misses: `Forfeit` removes that player and the match goes on, `EndMatch` ends it for everyone. |
| `reconnect_grace_seconds` | How long a disconnected player keeps their seat. `0` forfeits about a second after the last disconnect. |
| `end_below_active` | The match ends when the players still in it drop below this. |

`create` and `form_groups` validate the rules.

## Calls

| Phase | Calls |
|---|---|
| Lobby | `create`, `join`, `join_by_code`, `leave`, `kick`, `set_ready`, `start` |
| Queue | `enqueue`, `dequeue`, `form_groups` |
| In progress | `end_turn`, `skip_turn`, `forfeit`, `leave`, `finish`, `abort` |
| Lifecycle | `on_connect`, `on_disconnect` |
| Housekeeping | `prune_ended`, and the pure `rank_by_score` |

- `start` returns `E409` naming the participant while any seated player is `Disconnected`, that is while the lobby grace
  is pending. The host waits for the reconnect or for the grace deadline to remove them.
- A player is in at most one open or in-progress match. `create` and every join return `E409` while the player is in one.
- `private` lobbies get an 8-character join code drawn from `ctx.rng()`. The RNG is seeded from the timestamp, so a code
  is an unlisted link, not access control.
- The host migrates to the longest-present player when the host leaves.
- `finish(match_id, Ranking::Scores(..) | Ranking::Placements(..))` is idempotent: only the first call writes results and
  emits the end event. Both rankings become dense placements, 1 is the winner. Players still in the match rank first,
  then the ones who left or forfeited, even with a better score or placement. Listed players rank by score or placement
  and ties share a placement. Players you leave out tie right after the listed ones of their group. A participant listed
  twice is `E418`.
- When the players still in the match drop below `end_below_active`, or the miss policy is `EndMatch`, the crate ends the
  match itself. The remaining players share placement 1 and win, and the others rank by when they left, later is better.
  Call `finish` with scores from your own reducer before that if you want score-based results.
- Ended matches and their participants stay, as the results, until your module calls `prune_ended(before, limit)`. The
  crate never deletes an ended match on its own, and runs no retention schedule.
- Errors come from `stdb-error`: `E404` for a missing match or participant, `E409` for a wrong state, a full match or a
  turn that is not the caller's, `E403` for a non-member or non-host, `E418` for bad rules or a bad code. Messages name
  the match id and state, for example `E409: match 42 is InProgress, expected Open`.

## Queue

`enqueue(player, mode)` puts a player in line, one ticket per player. Each ticket gets a rising `queue_order`, which
decides who is first even when two players queue in one reducer at the same timestamp. Queueing again with another mode
switches the mode and keeps the place in line. `dequeue(player)` leaves the line and returns whether the player was in it.

`form_groups(&rules)` takes the tickets of `rules.mode`, oldest first, and starts a match for every full group of
`rules.capacity` players. Players beyond the last full group keep waiting. It reads the tickets once and only groups
from that snapshot, so a route that requeues players cannot make one call loop, and tickets queued during the call wait
for the next call. Before it seats a group it reads each ticket again and skips one that is gone, changed mode, or
belongs to a player now in a match (that ticket is deleted). Seats are shuffled and every queued player counts
as ready. The crate owns no queue scheduler: call `form_groups` from your own reducer or interval.

- A player in an open or in-progress match cannot queue (`E409`).
- `create`, `join`, `join_by_code` and the player's last disconnect delete their ticket, and `form_groups` deletes the
  ticket of a player who is already in a match.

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

- a lobby player is `Disconnected` and keeps the seat for `reconnect_grace_seconds`, then the deadline removes them
  from the lobby and emits `Left` through your route, unless a new connection restored them first;
- an in-progress player is `Disconnected` and keeps the seat for `reconnect_grace_seconds`, then the deadline forfeits
  them, unless a new connection restored them first. With a grace of `0` the deadline fires about a second later.

When the host restarts, it runs `client_disconnected` for every connection that was open, so no presence row outlives a
restart (checked on SpacetimeDB 2.17, including a killed host), and the grace deadlines of those players start from the
restart. The crate needs no `init` reducer for this.

`Disconnected` is a status clients read from the views, not an event. The hooks never run your signal route, so a route
error cannot reject a connection or undo a disconnect. The route runs when a deadline fires. SpacetimeDB runs the connection hooks around HTTP calls,
including CLI SQL queries. A query authenticated as a disconnected player can mark them active and restart their
grace period when the query ends. Use a separate identity to observe a disconnect in a local test.

## Events

A match transition emits `MatchEventV1` to your `stdb-signal` route in the same transaction. The crate writes all
rows before it emits, so a route that calls back into the crate sees consistent state. A route error rolls back the
transition and handler writes.

```rust
#[stdb_signal::route]
fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
    if let Some(event) = dispatch.emitted::<MatchEventV1>() {
        return on_match_event(ctx, event);
    }
    Ok(())
}
```

- The event carries `match_id` and the ordered `changes`: `Joined`, `Left`, `Started`, `Forfeited`, `TurnChanged`,
  `TurnTimedOut` and `Ended`. One call emits at most one event per match.
- When the last player leaves a lobby, the crate deletes the match and the event ends with `Left` followed by
  `Ended(MatchEndV1 { aborted: true })`. The match rows are gone by then, so `Ended` is the last signal for that id.
- A route that rejects `Ended` also rolls back the `abort` or `finish` call that made it, so recovering a stuck match
  depends on the route accepting the end event.
- Rewards and other writes you make in the route are atomic with the change.
- A scheduled transition (a turn timeout or a grace forfeit) runs in a reducer the scheduler calls. If your route fails
  there, the deadline row stays and fires again one interval later, so a match never freezes. The SpacetimeDB host logs
  each failed attempt, and `abort` ends the match by hand.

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
| `stdb_match_ticket_v1` | private table | players waiting in the queue |
| `stdb_match_interval_deadline_v1` | private scheduled table | turn and reconnect deadlines |
| `stdb_match_interval_deadline_run_v1` | scheduled reducer | applies a deadline if it is still current and deletes its row |
| `vw_stdb_match_my_match_v1` | view | the caller's match, with its join code |
| `vw_stdb_match_my_participants_v1` | view | the seats of the caller's match |
| `vw_stdb_match_my_turn_v1` | view | the turn of the caller's match |
| `vw_stdb_match_open_v1` | view | public open matches, never with a join code |

The views are procedural: a membership point read, then the match by primary key, and one single-column index lookup for
the seats. They read by primary key and single-column index only. A player sees a live match only through an active
membership. A player who left an unfinished match sees nothing there, and sees the results again once it ended. The open listing is an `AnonymousViewContext` view, so it is computed once
for every subscriber.

Deadlines are interval rows: SpacetimeDB keeps an interval row after its reducer ran, even when the reducer failed, and runs
it again one interval later. The reducer checks that the row is still current, applies the transition and deletes its own
row. A stale row is deleted without a change: a turn deadline needs the same turn number, and a grace deadline needs the
player still `Disconnected` with the same disconnect count. Every path that supersedes a deadline (the turn ends, the player
reconnects, the match ends) deletes its row. After a module restart the host queues interval rows again from the restart,
so a pending deadline can stretch by up to one interval.
