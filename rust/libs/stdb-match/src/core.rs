use crate::{
    DeadlineKindV1, GraceDeadlineV1, MatchChangeV1, MatchEndV1, MatchRulesV1, MatchStateV1, MissLimitV1, MissPolicyV1,
    ParticipantId, ParticipantStatusV1, Ranking, StdbMatchMembershipV1, StdbMatchParticipantV1, StdbMatchTicketV1,
    StdbMatchTurnV1, StdbMatchV1, TurnChangeV1, VisibilityV1,
};
use spacetimedb::{Identity, Timestamp};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet, VecDeque},
    time::Duration,
};
use stdb_error::{DbError, DbResult};
use stdb_validate::ValidationError;

/// Everything the state machine reads and writes for one match.
#[derive(Debug, Clone)]
pub(crate) struct Session {
    pub(crate) m: StdbMatchV1,
    pub(crate) parts: Vec<StdbMatchParticipantV1>,
    pub(crate) turn: Option<StdbMatchTurnV1>,
}

/// What a transition asks the database layer to do besides writing the session back.
#[derive(Debug, Default)]
pub(crate) struct Effects {
    pub(crate) changes: Vec<MatchChangeV1>,
    pub(crate) deadlines: Vec<(Duration, DeadlineKindV1)>,
    pub(crate) removed: Vec<StdbMatchParticipantV1>,
    pub(crate) dropped_code: Option<String>,
    pub(crate) delete_match: bool,
}

/// Whether a player's presence changed when a connection came or went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresenceChange {
    Online,
    Offline,
}

pub(crate) fn connected(other_connections: usize) -> Option<PresenceChange> {
    (other_connections == 0).then_some(PresenceChange::Online)
}

pub(crate) fn disconnected(remaining_connections: usize) -> Option<PresenceChange> {
    (remaining_connections == 0).then_some(PresenceChange::Offline)
}

/// Whether the transition ended the match. A deleted lobby counts, because its in-memory state is still `Open`.
pub(crate) fn ended(session: &Session, effects: &Effects) -> bool {
    effects.delete_match || session.m.state == MatchStateV1::Ended
}

pub(crate) fn in_play(part: &StdbMatchParticipantV1) -> bool {
    matches!(part.status, ParticipantStatusV1::Active | ParticipantStatusV1::Disconnected)
}

fn require_state(m: &StdbMatchV1, expected: MatchStateV1) -> DbResult<()> {
    if m.state == expected {
        return Ok(());
    }
    Err(DbError::Conflict(format!(
        "match {} is {:?}, expected {expected:?}",
        m.match_id, m.state
    )))
}

fn find_member(session: &Session, player: Identity) -> DbResult<usize> {
    session
        .parts
        .iter()
        .position(|part| part.player == player)
        .ok_or_else(|| DbError::Forbidden(format!("player {player} is not in match {}", session.m.match_id)))
}

fn find_playing(session: &Session, player: Identity) -> DbResult<usize> {
    let idx = find_member(session, player)?;
    if in_play(&session.parts[idx]) {
        return Ok(idx);
    }
    Err(DbError::Conflict(format!(
        "player {player} already left match {}",
        session.m.match_id
    )))
}

fn require_host(session: &Session, player: Identity) -> DbResult<()> {
    if session.m.host == Some(player) {
        return Ok(());
    }
    Err(DbError::Forbidden(format!(
        "player {player} is not the host of match {}",
        session.m.match_id
    )))
}

pub(crate) fn ensure_free(membership: Option<&StdbMatchMembershipV1>) -> DbResult<()> {
    match membership {
        Some(row) if row.active => Err(DbError::Conflict(format!(
            "player {} is already in match {}",
            row.player, row.match_id
        ))),
        _ => Ok(()),
    }
}

pub(crate) fn new_lobby(
    host: Identity,
    rules: MatchRulesV1,
    visibility: VisibilityV1,
    code: Option<String>,
    now: Timestamp,
) -> (Session, Effects) {
    let m = StdbMatchV1 {
        match_id: 0,
        mode: rules.mode.clone(),
        rules,
        state: MatchStateV1::Open,
        visibility,
        listing: visibility == VisibilityV1::Public,
        join_code: code,
        host: Some(host),
        created_at: now,
        started_at: None,
        ended_at: Timestamp::UNIX_EPOCH,
    };
    let mut session = Session {
        m,
        parts: Vec::new(),
        turn: None,
    };
    let mut effects = Effects::default();
    seat_player(&mut session, &mut effects, host, now);
    (session, effects)
}

/// Queued players already agreed to play, so the group is seated ready. The first player is the host.
pub(crate) fn new_group(players: &[Identity], rules: MatchRulesV1, now: Timestamp) -> DbResult<(Session, Effects)> {
    let Some((host, others)) = players.split_first() else {
        return Err(DbError::internal("a queued group has no players"));
    };
    let (mut session, mut effects) = new_lobby(*host, rules, VisibilityV1::Private, None, now);
    for player in others {
        effects.changes.extend(join(&mut session, *player, true, now)?.changes);
    }
    for part in &mut session.parts {
        part.ready = true;
    }
    Ok((session, effects))
}

/// The tickets of one `form_groups` call, oldest first. Tickets queued while the call runs are not in it.
pub(crate) fn queue_snapshot(mut tickets: Vec<StdbMatchTicketV1>) -> VecDeque<StdbMatchTicketV1> {
    tickets.sort_by_key(|ticket| ticket.queue_order);
    tickets.into()
}

/// Takes the next `capacity` tickets of the snapshot that `still_waiting` accepts, and consumes every ticket it looks
/// at, so a route that requeues players cannot make one call consider a ticket twice. `None` when too few valid tickets
/// remain.
pub(crate) fn next_group(
    snapshot: &mut VecDeque<StdbMatchTicketV1>,
    capacity: usize,
    mut still_waiting: impl FnMut(&StdbMatchTicketV1) -> bool,
) -> Option<Vec<StdbMatchTicketV1>> {
    let capacity = capacity.max(1);
    let mut group = Vec::with_capacity(capacity);
    while group.len() < capacity {
        let ticket = snapshot.pop_front()?;
        if still_waiting(&ticket) {
            group.push(ticket);
        }
    }
    Some(group)
}

/// Whether `current` is still the ticket the snapshot saw: same mode and the same queue position. A player who left and
/// queued again holds a new ticket that must wait for the next call.
pub(crate) fn is_same_ticket(snapshot: &StdbMatchTicketV1, current: &StdbMatchTicketV1, mode: &str) -> bool {
    current.mode == mode && current.queue_order == snapshot.queue_order
}

fn seat_player(session: &mut Session, effects: &mut Effects, player: Identity, now: Timestamp) {
    let seat = (0..)
        .find(|seat| session.parts.iter().all(|part| part.seat != *seat))
        .unwrap_or_default();
    session.parts.push(StdbMatchParticipantV1 {
        participant_id: 0,
        match_id: session.m.match_id,
        player,
        seat,
        ready: false,
        status: ParticipantStatusV1::Active,
        misses: 0,
        disconnects: 0,
        left_at: None,
        joined_at: now,
        score: None,
        placement: None,
        winner: false,
    });
    effects.changes.push(MatchChangeV1::Joined(player));
}

pub(crate) fn join(session: &mut Session, player: Identity, by_code: bool, now: Timestamp) -> DbResult<Effects> {
    require_state(&session.m, MatchStateV1::Open)?;
    if !by_code && session.m.visibility == VisibilityV1::Private {
        return Err(DbError::Forbidden(format!(
            "match {} is private, join it with its code",
            session.m.match_id
        )));
    }
    if session.parts.len() >= usize::from(session.m.rules.capacity) {
        return Err(DbError::Conflict(format!("match {} is full", session.m.match_id)));
    }
    let mut effects = Effects::default();
    seat_player(session, &mut effects, player, now);
    Ok(effects)
}

fn migrate_host(session: &mut Session, leaver: Identity) {
    if session.m.host != Some(leaver) {
        return;
    }
    session.m.host = session
        .parts
        .iter()
        .filter(|part| in_play(part))
        .min_by_key(|part| (part.joined_at, part.participant_id, part.seat))
        .map(|part| part.player);
}

fn remove_from_lobby(session: &mut Session, effects: &mut Effects, idx: usize) {
    let part = session.parts.remove(idx);
    effects.changes.push(MatchChangeV1::Left(part.player));
    let leaver = part.player;
    effects.removed.push(part);
    if session.parts.is_empty() {
        effects.delete_match = true;
        effects.dropped_code = session.m.join_code.take();
        effects.changes.push(MatchChangeV1::Ended(MatchEndV1 { aborted: true }));
        return;
    }
    migrate_host(session, leaver);
}

pub(crate) fn kick(session: &mut Session, host: Identity, target: Identity) -> DbResult<Effects> {
    require_state(&session.m, MatchStateV1::Open)?;
    require_host(session, host)?;
    if host == target {
        return Err(DbError::Conflict(format!(
            "the host cannot kick themselves from match {}",
            session.m.match_id
        )));
    }
    let idx = find_member(session, target)?;
    let mut effects = Effects::default();
    remove_from_lobby(session, &mut effects, idx);
    Ok(effects)
}

pub(crate) fn set_ready(session: &mut Session, player: Identity, ready: bool) -> DbResult<Effects> {
    require_state(&session.m, MatchStateV1::Open)?;
    let idx = find_member(session, player)?;
    session.parts[idx].ready = ready;
    Ok(Effects::default())
}

pub(crate) fn start(session: &mut Session, host: Identity, order: &[ParticipantId], now: Timestamp) -> DbResult<Effects> {
    require_state(&session.m, MatchStateV1::Open)?;
    require_host(session, host)?;
    let rules = &session.m.rules;
    if let Some(away) = session
        .parts
        .iter()
        .find(|part| part.status == ParticipantStatusV1::Disconnected)
    {
        return Err(DbError::Conflict(format!(
            "match {} cannot start while participant {} is disconnected",
            session.m.match_id, away.participant_id
        )));
    }
    if session.parts.len() < usize::from(rules.min_players) {
        return Err(DbError::Conflict(format!(
            "match {} has {} players, needs {}",
            session.m.match_id,
            session.parts.len(),
            rules.min_players
        )));
    }
    if rules.require_ready && session.parts.iter().any(|part| !part.ready) {
        return Err(DbError::Conflict(format!(
            "match {} needs every player ready",
            session.m.match_id
        )));
    }
    assign_seats(session, order)?;

    session.m.state = MatchStateV1::InProgress;
    session.m.started_at = Some(now);
    session.m.listing = false;
    let mut effects = Effects {
        dropped_code: session.m.join_code.take(),
        ..Effects::default()
    };
    effects.changes.push(MatchChangeV1::Started);
    if session.m.rules.turn_based {
        let first = session
            .parts
            .iter()
            .position(|part| part.seat == 0)
            .ok_or_else(|| DbError::internal(format!("match {} has no seat 0", session.m.match_id)))?;
        begin_turn(session, &mut effects, 1, first, now);
    }
    Ok(effects)
}

fn assign_seats(session: &mut Session, order: &[ParticipantId]) -> DbResult<()> {
    let seats: HashMap<ParticipantId, u16> = (0..).zip(order).map(|(seat, id)| (*id, seat)).collect();
    if seats.len() != session.parts.len() || session.parts.iter().any(|part| !seats.contains_key(&part.participant_id)) {
        return Err(DbError::internal(format!(
            "seat order does not match the participants of match {}",
            session.m.match_id
        )));
    }
    for part in &mut session.parts {
        part.seat = seats[&part.participant_id];
    }
    Ok(())
}

fn begin_turn(session: &mut Session, effects: &mut Effects, turn: u32, idx: usize, now: Timestamp) {
    let part = &session.parts[idx];
    let length = session
        .m
        .rules
        .turn_seconds
        .map(|seconds| Duration::from_secs(u64::from(seconds)));
    let deadline = length.map(|length| now + length);
    session.turn = Some(StdbMatchTurnV1 {
        match_id: session.m.match_id,
        turn,
        seat: part.seat,
        player: part.player,
        started_at: now,
        deadline,
    });
    effects.changes.push(MatchChangeV1::TurnChanged(TurnChangeV1 {
        turn,
        player: part.player,
    }));
    if let Some(length) = length {
        effects.deadlines.push((length, DeadlineKindV1::Turn(turn)));
    }
}

fn advance_turn(session: &mut Session, effects: &mut Effects, now: Timestamp) {
    let Some(current) = session.turn.as_ref() else {
        return;
    };
    let (turn, seat) = (current.turn, current.seat);
    let next = session
        .parts
        .iter()
        .enumerate()
        .filter(|(_, part)| in_play(part))
        .min_by_key(|(_, part)| (part.seat <= seat, part.seat))
        .map(|(idx, _)| idx);
    if let Some(idx) = next {
        begin_turn(session, effects, turn + 1, idx, now);
    }
}

fn require_turn_of(session: &Session, player: Identity) -> DbResult<usize> {
    let match_id = session.m.match_id;
    require_state(&session.m, MatchStateV1::InProgress)?;
    let turn = session
        .turn
        .as_ref()
        .ok_or_else(|| DbError::Conflict(format!("match {match_id} has no turns")))?;
    let idx = find_playing(session, player)?;
    if turn.player != player {
        return Err(DbError::Conflict(format!(
            "it is not the turn of player {player} in match {match_id}, turn {} is not theirs",
            turn.turn
        )));
    }
    Ok(idx)
}

pub(crate) fn end_turn(session: &mut Session, player: Identity, now: Timestamp) -> DbResult<Effects> {
    let idx = require_turn_of(session, player)?;
    session.parts[idx].misses = 0;
    let mut effects = Effects::default();
    advance_turn(session, &mut effects, now);
    Ok(effects)
}

pub(crate) fn skip_turn(session: &mut Session, player: Identity, now: Timestamp) -> DbResult<Effects> {
    let idx = require_turn_of(session, player)?;
    let mut effects = Effects::default();
    miss_turn(session, &mut effects, idx, now);
    Ok(effects)
}

pub(crate) fn turn_deadline(session: &mut Session, turn: u32, now: Timestamp) -> Effects {
    let mut effects = Effects::default();
    if session.m.state != MatchStateV1::InProgress {
        return effects;
    }
    let Some(current) = session.turn.as_ref().filter(|current| current.turn == turn) else {
        return effects;
    };
    let Some(idx) = session.parts.iter().position(|part| part.player == current.player) else {
        return effects;
    };
    miss_turn(session, &mut effects, idx, now);
    effects
}

fn miss_turn(session: &mut Session, effects: &mut Effects, idx: usize, now: Timestamp) {
    let player = session.parts[idx].player;
    if let Some(turn) = session.turn.as_ref() {
        effects
            .changes
            .push(MatchChangeV1::TurnTimedOut(TurnChangeV1 { turn: turn.turn, player }));
    }
    let limit = session.m.rules.miss_limit;
    let part = &mut session.parts[idx];
    part.misses = part.misses.saturating_add(1);
    let Some(MissLimitV1 { policy, .. }) = limit.filter(|limit| part.misses >= limit.count) else {
        advance_turn(session, effects, now);
        return;
    };
    match policy {
        MissPolicyV1::Forfeit => depart(session, effects, idx, ParticipantStatusV1::Forfeited, now),
        MissPolicyV1::EndMatch => {
            mark_departed(session, effects, idx, ParticipantStatusV1::Forfeited, now);
            end_with_survivors(session, effects, now);
        },
    }
}

fn mark_departed(session: &mut Session, effects: &mut Effects, idx: usize, status: ParticipantStatusV1, now: Timestamp) {
    let part = &mut session.parts[idx];
    part.status = status;
    part.left_at = Some(now);
    let player = part.player;
    effects.changes.push(match status {
        ParticipantStatusV1::Forfeited => MatchChangeV1::Forfeited(player),
        _ => MatchChangeV1::Left(player),
    });
    migrate_host(session, player);
}

fn depart(session: &mut Session, effects: &mut Effects, idx: usize, status: ParticipantStatusV1, now: Timestamp) {
    let player = session.parts[idx].player;
    mark_departed(session, effects, idx, status, now);
    let remaining = session.parts.iter().filter(|part| in_play(part)).count();
    if remaining == 0 || remaining < usize::from(session.m.rules.end_below_active) {
        end_with_survivors(session, effects, now);
        return;
    }
    if session.turn.as_ref().is_some_and(|turn| turn.player == player) {
        advance_turn(session, effects, now);
    }
}

pub(crate) fn forfeit(session: &mut Session, player: Identity, now: Timestamp) -> DbResult<Effects> {
    require_state(&session.m, MatchStateV1::InProgress)?;
    let idx = find_playing(session, player)?;
    let mut effects = Effects::default();
    depart(session, &mut effects, idx, ParticipantStatusV1::Forfeited, now);
    Ok(effects)
}

pub(crate) fn leave(session: &mut Session, player: Identity, now: Timestamp) -> DbResult<Effects> {
    let mut effects = Effects::default();
    match session.m.state {
        MatchStateV1::Open => {
            let idx = find_member(session, player)?;
            remove_from_lobby(session, &mut effects, idx);
        },
        MatchStateV1::InProgress => {
            let idx = find_playing(session, player)?;
            depart(session, &mut effects, idx, ParticipantStatusV1::Left, now);
        },
        MatchStateV1::Ended => {
            return Err(DbError::Conflict(format!("match {} is Ended", session.m.match_id)));
        },
    }
    Ok(effects)
}

pub(crate) fn player_offline(session: &mut Session, player: Identity) -> Effects {
    let mut effects = Effects::default();
    let Some(idx) = session.parts.iter().position(|part| part.player == player && in_play(part)) else {
        return effects;
    };
    if session.m.state == MatchStateV1::Ended {
        return effects;
    }
    let grace = Duration::from_secs(u64::from(session.m.rules.reconnect_grace_seconds.max(1)));
    let part = &mut session.parts[idx];
    part.status = ParticipantStatusV1::Disconnected;
    part.disconnects += 1;
    effects.deadlines.push((
        grace,
        DeadlineKindV1::Grace(GraceDeadlineV1 {
            participant_id: part.participant_id,
            disconnects: part.disconnects,
        }),
    ));
    effects
}

pub(crate) fn player_online(session: &mut Session, player: Identity) -> Effects {
    if session.m.state == MatchStateV1::Ended {
        return Effects::default();
    }
    let reconnecting = session
        .parts
        .iter_mut()
        .find(|part| part.player == player && part.status == ParticipantStatusV1::Disconnected);
    if let Some(part) = reconnecting {
        part.status = ParticipantStatusV1::Active;
    }
    Effects::default()
}

/// Whether the deadline still describes the match: the same turn is on, or the same disconnect is still waiting.
pub(crate) fn is_current(kind: &DeadlineKindV1, session: &Session) -> bool {
    match kind {
        DeadlineKindV1::Turn(turn) => {
            session.m.state == MatchStateV1::InProgress && session.turn.as_ref().is_some_and(|current| current.turn == *turn)
        },
        DeadlineKindV1::Grace(grace) => {
            session.m.state != MatchStateV1::Ended && waiting_grace(session, grace.participant_id, grace.disconnects).is_some()
        },
    }
}

fn waiting_grace(session: &Session, participant_id: ParticipantId, disconnects: u32) -> Option<usize> {
    session.parts.iter().position(|part| {
        part.participant_id == participant_id
            && part.status == ParticipantStatusV1::Disconnected
            && part.disconnects == disconnects
    })
}

pub(crate) fn grace_deadline(
    session: &mut Session,
    participant_id: ParticipantId,
    disconnects: u32,
    now: Timestamp,
) -> Effects {
    let mut effects = Effects::default();
    let Some(idx) = waiting_grace(session, participant_id, disconnects) else {
        return effects;
    };
    match session.m.state {
        MatchStateV1::Open => remove_from_lobby(session, &mut effects, idx),
        MatchStateV1::InProgress => depart(session, &mut effects, idx, ParticipantStatusV1::Forfeited, now),
        MatchStateV1::Ended => {},
    }
    effects
}

pub(crate) fn finish(session: &mut Session, ranking: Ranking<'_>, now: Timestamp) -> DbResult<Effects> {
    if session.m.state == MatchStateV1::Ended {
        return Ok(Effects::default());
    }
    require_state(&session.m, MatchStateV1::InProgress)?;
    let (placements, scores) = match ranking {
        Ranking::Scores(listed) => {
            check_participants(session, listed.iter().map(|(id, _)| *id))?;
            (tiered_ranking(&session.parts, listed), listed.to_vec())
        },
        Ranking::Placements(listed) => {
            check_participants(session, listed.iter().map(|(id, _)| *id))?;
            let keys: Vec<(ParticipantId, Reverse<u16>)> = listed.iter().map(|(id, place)| (*id, Reverse(*place))).collect();
            (tiered_ranking(&session.parts, &keys), Vec::new())
        },
    };
    let mut effects = Effects::default();
    end_with(session, &mut effects, &placements, &scores, false, now);
    Ok(effects)
}

fn check_participants(session: &Session, ids: impl Iterator<Item = ParticipantId>) -> DbResult<()> {
    let mut seen = HashSet::new();
    for id in ids {
        if session.parts.iter().all(|part| part.participant_id != id) {
            return Err(DbError::NotFound(format!(
                "participant {id} is not in match {}",
                session.m.match_id
            )));
        }
        if !seen.insert(id) {
            return Err(ValidationError::field_invalid(
                "ranking",
                format!("lists participant {id} of match {} twice", session.m.match_id),
            ));
        }
    }
    Ok(())
}

/// Dense placements for every participant: players still in the match first, then the ones who left. Inside each group
/// the listed ones come first, best key first with ties sharing a placement, and the unlisted ones tie after them.
fn tiered_ranking<K: Ord + Copy>(parts: &[StdbMatchParticipantV1], listed: &[(ParticipantId, K)]) -> Vec<(ParticipantId, u16)> {
    let mut ranking: Vec<(ParticipantId, u16)> = Vec::new();
    for staying in [true, false] {
        let group = parts
            .iter()
            .filter(|part| in_play(part) == staying)
            .map(|part| part.participant_id);
        let (keyed, unkeyed): (Vec<_>, Vec<_>) = group.partition(|id| listed.iter().any(|(listed_id, _)| listed_id == id));
        let keyed: Vec<(ParticipantId, K)> = listed.iter().copied().filter(|(id, _)| keyed.contains(id)).collect();
        ranking.extend(dense_ranks(keyed, last_placement(&ranking)));
        let tied: Vec<(ParticipantId, ())> = unkeyed.into_iter().map(|id| (id, ())).collect();
        ranking.extend(dense_ranks(tied, last_placement(&ranking)));
    }
    ranking
}

fn last_placement(ranking: &[(ParticipantId, u16)]) -> u16 {
    ranking.iter().map(|(_, placement)| *placement).max().unwrap_or(0)
}

pub(crate) fn abort(session: &mut Session, now: Timestamp) -> Effects {
    let mut effects = Effects::default();
    if session.m.state == MatchStateV1::Ended {
        return effects;
    }
    end_with(session, &mut effects, &[], &[], true, now);
    effects
}

fn end_with_survivors(session: &mut Session, effects: &mut Effects, now: Timestamp) {
    let placements = survivor_ranking(&session.parts);
    end_with(session, effects, &placements, &[], false, now);
}

fn end_with(
    session: &mut Session,
    effects: &mut Effects,
    placements: &[(ParticipantId, u16)],
    scores: &[(ParticipantId, i64)],
    aborted: bool,
    now: Timestamp,
) {
    session.m.state = MatchStateV1::Ended;
    session.m.ended_at = now;
    session.m.listing = false;
    if effects.dropped_code.is_none() {
        effects.dropped_code = session.m.join_code.take();
    }
    session.turn = None;
    for part in &mut session.parts {
        part.placement = placements
            .iter()
            .find(|(id, _)| *id == part.participant_id)
            .map(|(_, placement)| *placement);
        part.score = scores
            .iter()
            .find(|(id, _)| *id == part.participant_id)
            .map(|(_, score)| *score);
        part.winner = part.placement == Some(1);
    }
    effects.changes.push(MatchChangeV1::Ended(MatchEndV1 { aborted }));
}

/// Places players who are still in the match first, all tied, then the others by when they left: later is better.
pub(crate) fn survivor_ranking(parts: &[StdbMatchParticipantV1]) -> Vec<(ParticipantId, u16)> {
    let mut ranking: Vec<(ParticipantId, u16)> = parts
        .iter()
        .filter(|part| in_play(part))
        .map(|part| (part.participant_id, 1))
        .collect();
    let mut leavers: Vec<&StdbMatchParticipantV1> = parts.iter().filter(|part| !in_play(part)).collect();
    leavers.sort_by(|a, b| b.left_at.cmp(&a.left_at).then(a.participant_id.cmp(&b.participant_id)));
    let mut placement = u16::from(!ranking.is_empty());
    let mut previous = None;
    for part in leavers {
        if previous != Some(part.left_at) {
            placement += 1;
            previous = Some(part.left_at);
        }
        ranking.push((part.participant_id, placement));
    }
    ranking
}

/// Dense ranking of `scores`, high first. Ties share a placement. Participants in `left` rank after all the others,
/// continuing the placements, ordered among themselves the same way.
pub fn rank_by_score(scores: &[(ParticipantId, i64)], left: &[ParticipantId]) -> Vec<(ParticipantId, u16)> {
    let (gone, staying): (Vec<_>, Vec<_>) = scores.iter().copied().partition(|(id, _)| left.contains(id));
    let mut ranking = dense_ranks(staying, 0);
    let last = ranking.iter().map(|(_, placement)| *placement).max().unwrap_or(0);
    ranking.extend(dense_ranks(gone, last));
    ranking
}

fn dense_ranks<K: Ord + Copy>(mut scores: Vec<(ParticipantId, K)>, after: u16) -> Vec<(ParticipantId, u16)> {
    scores.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut placement = after;
    let mut previous = None;
    scores
        .into_iter()
        .map(|(id, score)| {
            if previous != Some(score) {
                placement += 1;
                previous = Some(score);
            }
            (id, placement)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(n: u8) -> Identity {
        Identity::from_byte_array([n; 32])
    }

    fn at(secs: i64) -> Timestamp {
        Timestamp::from_micros_since_unix_epoch(secs * 1_000_000)
    }

    fn playing(rules: MatchRulesV1, players: u8) -> Session {
        let (mut session, _) = new_lobby(player(1), rules, VisibilityV1::Public, None, at(0));
        session.m.match_id = 7;
        for n in 2..=players {
            join(&mut session, player(n), false, at(0)).unwrap();
        }
        for (id, part) in (1..).zip(session.parts.iter_mut()) {
            part.participant_id = id;
            part.match_id = 7;
        }
        let order: Vec<ParticipantId> = session.parts.iter().map(|part| part.participant_id).collect();
        start(&mut session, player(1), &order, at(10)).unwrap();
        session
    }

    fn turn_rules(players: u16) -> MatchRulesV1 {
        MatchRulesV1 {
            mode: "duel".to_string(),
            capacity: players,
            min_players: players.min(2),
            require_ready: false,
            turn_based: true,
            turn_seconds: Some(30),
            miss_limit: None,
            reconnect_grace_seconds: 0,
            end_below_active: 1,
        }
    }

    fn miss_limit(count: u16, policy: MissPolicyV1) -> Option<MissLimitV1> {
        Some(MissLimitV1 { count, policy })
    }

    fn status(session: &Session, n: u8) -> ParticipantStatusV1 {
        session.parts.iter().find(|part| part.player == player(n)).unwrap().status
    }

    fn turn_player(session: &Session) -> Identity {
        session.turn.as_ref().unwrap().player
    }

    #[test]
    fn turn_advance_skips_players_who_are_out_and_wraps_around() {
        let mut session = playing(turn_rules(4), 4);
        assert_eq!(turn_player(&session), player(1));
        forfeit(&mut session, player(2), at(11)).unwrap();
        forfeit(&mut session, player(4), at(11)).unwrap();

        end_turn(&mut session, player(1), at(12)).unwrap();
        assert_eq!(turn_player(&session), player(3));
        end_turn(&mut session, player(3), at(13)).unwrap();
        assert_eq!(turn_player(&session), player(1));
        assert_eq!(session.turn.as_ref().unwrap().turn, 3);
    }

    #[test]
    fn reaching_the_miss_limit_can_forfeit_the_player_and_the_match_goes_on() {
        let mut rules = turn_rules(3);
        rules.miss_limit = miss_limit(2, MissPolicyV1::Forfeit);
        let mut session = playing(rules, 3);

        turn_deadline(&mut session, 1, at(40));
        assert_eq!(status(&session, 1), ParticipantStatusV1::Active);
        assert_eq!(turn_player(&session), player(2));
        end_turn(&mut session, player(2), at(41)).unwrap();
        end_turn(&mut session, player(3), at(42)).unwrap();

        let effects = turn_deadline(&mut session, 4, at(80));
        assert_eq!(status(&session, 1), ParticipantStatusV1::Forfeited);
        assert_eq!(session.m.state, MatchStateV1::InProgress);
        assert_eq!(turn_player(&session), player(2));
        assert!(effects.changes.contains(&MatchChangeV1::Forfeited(player(1))));
    }

    #[test]
    fn reaching_the_miss_limit_can_end_the_match_instead() {
        let mut rules = turn_rules(3);
        rules.miss_limit = miss_limit(1, MissPolicyV1::EndMatch);
        let mut session = playing(rules, 3);

        let effects = turn_deadline(&mut session, 1, at(40));
        assert_eq!(session.m.state, MatchStateV1::Ended);
        assert_eq!(
            effects.changes.last(),
            Some(&MatchChangeV1::Ended(MatchEndV1 { aborted: false }))
        );
        let winners: Vec<Identity> = session
            .parts
            .iter()
            .filter(|part| part.winner)
            .map(|part| part.player)
            .collect();
        assert_eq!(winners, vec![player(2), player(3)]);
    }

    #[test]
    fn host_moves_to_the_longest_present_player() {
        let (mut session, _) = new_lobby(player(1), turn_rules(4), VisibilityV1::Public, None, at(0));
        join(&mut session, player(3), false, at(5)).unwrap();
        join(&mut session, player(2), false, at(3)).unwrap();

        leave(&mut session, player(1), at(9)).unwrap();
        assert_eq!(session.m.host, Some(player(2)));
        leave(&mut session, player(2), at(9)).unwrap();
        assert_eq!(session.m.host, Some(player(3)));

        let effects = leave(&mut session, player(3), at(9)).unwrap();
        assert!(effects.delete_match);
    }

    #[test]
    fn rank_by_score_shares_ties_and_ranks_players_who_left_last() {
        let scores = [(1, 50), (2, 80), (3, 80), (4, 10), (5, 99)];
        assert_eq!(rank_by_score(&scores, &[5]), vec![(2, 1), (3, 1), (1, 2), (4, 3), (5, 4)]);
        assert!(rank_by_score(&[], &[1]).is_empty());
    }

    fn ticket(n: u8, order: u64) -> StdbMatchTicketV1 {
        StdbMatchTicketV1 {
            player: player(n),
            mode: "duel".to_string(),
            entered_at: at(0),
            queue_order: order,
        }
    }

    fn group_players(group: Option<Vec<StdbMatchTicketV1>>) -> Option<Vec<Identity>> {
        group.map(|group| group.iter().map(|ticket| ticket.player).collect())
    }

    #[test]
    fn queued_players_form_groups_by_queue_order_even_with_equal_timestamps() {
        let mut snapshot = queue_snapshot(vec![ticket(1, 3), ticket(2, 1), ticket(3, 2), ticket(4, 4)]);

        let group = next_group(&mut snapshot, 2, |_| true);
        assert_eq!(group_players(group), Some(vec![player(2), player(3)]));
        let group = next_group(&mut snapshot, 2, |_| true);
        assert_eq!(group_players(group), Some(vec![player(1), player(4)]));
    }

    #[test]
    fn a_requeued_player_holds_a_new_ticket_that_is_not_the_snapshot_one() {
        let seen = ticket(1, 1);
        assert!(is_same_ticket(&seen, &ticket(1, 1), "duel"));
        assert!(!is_same_ticket(&seen, &ticket(1, 9), "duel"));
        assert!(!is_same_ticket(&seen, &ticket(1, 1), "ranked"));
    }

    #[test]
    fn a_short_queue_forms_no_group() {
        let mut snapshot = queue_snapshot(vec![ticket(1, 1)]);
        assert!(next_group(&mut snapshot, 2, |_| true).is_none());
    }

    #[test]
    fn a_ticket_that_is_no_longer_valid_is_skipped_not_grouped() {
        let mut snapshot = queue_snapshot(vec![ticket(1, 1), ticket(2, 2), ticket(3, 3), ticket(4, 4)]);
        let seated = [player(2)];

        let first = next_group(&mut snapshot, 2, |t| !seated.contains(&t.player));
        assert_eq!(group_players(first), Some(vec![player(1), player(3)]));
        assert!(next_group(&mut snapshot, 2, |t| !seated.contains(&t.player)).is_none());
    }

    #[test]
    fn a_route_that_requeues_players_cannot_make_a_call_loop_or_repeat_a_ticket() {
        let mut snapshot = queue_snapshot((1..=6).map(|n| ticket(n, u64::from(n))).collect());
        let mut considered: Vec<Identity> = Vec::new();
        let mut groups = 0;

        while next_group(&mut snapshot, 2, |t| {
            considered.push(t.player);
            true
        })
        .is_some()
        {
            groups += 1;
            assert!(groups <= 3, "the loop must end with the snapshot");
        }

        assert_eq!(groups, 3);
        let mut unique = considered.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), considered.len());
        assert!(snapshot.is_empty());
    }

    #[test]
    fn a_queued_group_starts_with_everyone_ready_even_when_ready_is_required() {
        let mut rules = turn_rules(2);
        rules.require_ready = true;
        let (mut session, _) = new_group(&[player(1), player(2)], rules, at(0)).unwrap();
        for (id, part) in (1..).zip(session.parts.iter_mut()) {
            part.participant_id = id;
        }

        start(&mut session, player(1), &[1, 2], at(1)).unwrap();
        assert_eq!(session.m.state, MatchStateV1::InProgress);
        assert_eq!(turn_player(&session), player(1));
    }

    #[test]
    fn a_deadline_is_current_only_while_its_turn_is_on() {
        let mut session = playing(turn_rules(2), 2);
        assert!(is_current(&DeadlineKindV1::Turn(1), &session));
        end_turn(&mut session, player(1), at(11)).unwrap();
        assert!(!is_current(&DeadlineKindV1::Turn(1), &session));
        assert!(is_current(&DeadlineKindV1::Turn(2), &session));

        finish(&mut session, Ranking::Scores(&[(1, 1), (2, 2)]), at(12)).unwrap();
        assert!(!is_current(&DeadlineKindV1::Turn(2), &session));
    }

    #[test]
    fn a_stale_turn_deadline_does_nothing() {
        let mut session = playing(turn_rules(2), 2);
        end_turn(&mut session, player(1), at(11)).unwrap();
        let before = session.turn.clone();

        let effects = turn_deadline(&mut session, 1, at(40));
        assert!(effects.changes.is_empty());
        assert_eq!(session.turn, before);
        assert_eq!(session.parts[0].misses, 0);
    }

    #[test]
    fn finish_reports_the_end_once() {
        let mut session = playing(turn_rules(2), 2);
        let scores = [(1, 5), (2, 9)];

        let first = finish(&mut session, Ranking::Scores(&scores), at(50)).unwrap();
        assert_eq!(first.changes, vec![MatchChangeV1::Ended(MatchEndV1 { aborted: false })]);
        let ranked = session.clone();

        let second = finish(&mut session, Ranking::Scores(&[(1, 100), (2, 0)]), at(60)).unwrap();
        assert!(second.changes.is_empty());
        assert_eq!(session.parts, ranked.parts);
        assert_eq!(session.m.ended_at, at(50));
        assert!(session.parts[1].winner);
        assert_eq!(session.parts[1].score, Some(9));
    }

    #[test]
    fn a_player_in_an_active_match_cannot_join_another() {
        let mut row = StdbMatchMembershipV1 {
            player: player(1),
            match_id: 3,
            participant_id: 4,
            active: true,
        };
        let err = ensure_free(Some(&row)).unwrap_err().to_string();
        assert_eq!(err, format!("E409: player {} is already in match 3", player(1)));

        row.active = false;
        assert!(ensure_free(Some(&row)).is_ok());
        assert!(ensure_free(None).is_ok());
    }

    #[test]
    fn a_stale_grace_deadline_after_a_reconnect_does_nothing() {
        let mut rules = turn_rules(2);
        rules.reconnect_grace_seconds = 60;
        let mut session = playing(rules, 2);

        let first = player_offline(&mut session, player(2));
        let Some((
            interval,
            DeadlineKindV1::Grace(GraceDeadlineV1 {
                participant_id,
                disconnects,
            }),
        )) = first.deadlines.first().copied()
        else {
            panic!("no grace deadline was scheduled");
        };
        assert_eq!(interval, Duration::from_secs(60));
        player_online(&mut session, player(2));
        player_offline(&mut session, player(2));

        let stale = grace_deadline(&mut session, participant_id, disconnects, at(80));
        assert!(stale.changes.is_empty());
        assert_eq!(status(&session, 2), ParticipantStatusV1::Disconnected);

        let current = grace_deadline(&mut session, participant_id, disconnects + 1, at(90));
        assert_eq!(status(&session, 2), ParticipantStatusV1::Forfeited);
        assert!(current.changes.contains(&MatchChangeV1::Forfeited(player(2))));
    }

    #[test]
    fn a_grace_of_zero_still_waits_one_interval_before_forfeiting() {
        let mut session = playing(turn_rules(2), 2);

        let effects = player_offline(&mut session, player(2));
        assert_eq!(status(&session, 2), ParticipantStatusV1::Disconnected);
        assert!(effects.changes.is_empty());
        assert_eq!(
            effects.deadlines.first().map(|(interval, _)| *interval),
            Some(Duration::from_secs(1))
        );
    }

    #[test]
    fn a_player_stays_online_while_any_connection_remains() {
        let mut open = Vec::new();
        let mut apply = |connect: Option<u8>, drop: Option<u8>| {
            if let Some(id) = connect {
                let change = connected(open.len());
                open.push(id);
                return change;
            }
            open.retain(|id| Some(*id) != drop);
            disconnected(open.len())
        };

        assert_eq!(apply(Some(1), None), Some(PresenceChange::Online));
        assert_eq!(apply(Some(2), None), None);
        assert_eq!(apply(None, Some(1)), None);
        assert_eq!(apply(None, Some(2)), Some(PresenceChange::Offline));

        assert_eq!(apply(Some(3), None), Some(PresenceChange::Online));
        assert_eq!(apply(None, Some(3)), Some(PresenceChange::Offline));
        assert_eq!(apply(Some(4), None), Some(PresenceChange::Online));
    }

    #[test]
    fn dropping_below_the_minimum_ends_the_match_with_survivors_first() {
        let mut rules = turn_rules(4);
        rules.end_below_active = 2;
        let mut session = playing(rules, 4);

        leave(&mut session, player(2), at(20)).unwrap();
        forfeit(&mut session, player(3), at(30)).unwrap();
        assert_eq!(session.m.state, MatchStateV1::InProgress);
        let effects = forfeit(&mut session, player(4), at(40)).unwrap();

        assert_eq!(session.m.state, MatchStateV1::Ended);
        assert_eq!(
            effects.changes.last(),
            Some(&MatchChangeV1::Ended(MatchEndV1 { aborted: false }))
        );
        let placements: Vec<Option<u16>> = session.parts.iter().map(|part| part.placement).collect();
        assert_eq!(placements, vec![Some(1), Some(4), Some(3), Some(2)]);
        assert!(session.parts[0].winner && !session.parts[1].winner);
    }

    fn open_lobby(players: u8, grace: u32) -> Session {
        let mut rules = turn_rules(4);
        rules.reconnect_grace_seconds = grace;
        let (mut session, _) = new_lobby(player(1), rules, VisibilityV1::Public, None, at(0));
        session.m.match_id = 7;
        for n in 2..=players {
            join(&mut session, player(n), false, at(0)).unwrap();
        }
        for (id, part) in (1..).zip(session.parts.iter_mut()) {
            part.participant_id = id;
            part.match_id = 7;
        }
        session
    }

    fn grace_of(effects: &Effects) -> (u64, u32) {
        let Some((_, DeadlineKindV1::Grace(grace))) = effects.deadlines.first().copied() else {
            panic!("no grace deadline was scheduled");
        };
        (grace.participant_id, grace.disconnects)
    }

    #[test]
    fn a_lobby_disconnect_keeps_the_seat_and_emits_nothing_until_the_grace_runs_out() {
        let mut session = open_lobby(2, 30);

        let offline = player_offline(&mut session, player(2));
        assert!(offline.changes.is_empty() && !offline.delete_match && offline.removed.is_empty());
        assert_eq!(session.parts.len(), 2);
        assert_eq!(
            offline.deadlines.first().map(|(interval, _)| *interval),
            Some(Duration::from_secs(30))
        );
        let (participant_id, disconnects) = grace_of(&offline);
        assert!(is_current(
            &DeadlineKindV1::Grace(GraceDeadlineV1 {
                participant_id,
                disconnects
            }),
            &session
        ));

        let expired = grace_deadline(&mut session, participant_id, disconnects, at(40));
        assert_eq!(expired.changes, vec![MatchChangeV1::Left(player(2))]);
        assert_eq!(expired.removed.len(), 1);
        assert_eq!(session.parts.len(), 1);
    }

    #[test]
    fn a_lobby_player_who_reconnects_in_time_keeps_the_seat() {
        let mut session = open_lobby(2, 30);
        let (participant_id, disconnects) = grace_of(&player_offline(&mut session, player(2)));

        player_online(&mut session, player(2));
        assert_eq!(status(&session, 2), ParticipantStatusV1::Active);
        assert!(!is_current(
            &DeadlineKindV1::Grace(GraceDeadlineV1 {
                participant_id,
                disconnects
            }),
            &session
        ));
        let stale = grace_deadline(&mut session, participant_id, disconnects, at(40));
        assert!(stale.changes.is_empty());
        assert_eq!(session.parts.len(), 2);
    }

    #[test]
    fn start_names_the_disconnected_player_before_the_headcount() {
        let mut session = open_lobby(2, 30);
        session.m.rules = turn_rules(3);
        session.m.rules.min_players = 3;
        player_offline(&mut session, player(2));
        let away = session
            .parts
            .iter()
            .find(|part| part.player == player(2))
            .unwrap()
            .participant_id;

        let err = start(&mut session, player(1), &[1, 2], at(5)).unwrap_err();
        assert!(
            matches!(&err, DbError::Conflict(msg) if msg.contains(&format!("participant {away}"))),
            "{err:?}"
        );
    }

    #[test]
    fn start_refuses_while_a_seated_player_is_disconnected() {
        let mut rules = turn_rules(2);
        rules.require_ready = true;
        let mut session = open_lobby(2, 30);
        session.m.rules = rules;
        for part in &mut session.parts {
            part.ready = true;
        }
        player_offline(&mut session, player(2));
        let away = session
            .parts
            .iter()
            .find(|part| part.player == player(2))
            .unwrap()
            .participant_id;

        let err = start(&mut session, player(1), &[1, 2], at(5)).unwrap_err();
        assert!(
            matches!(&err, DbError::Conflict(msg) if msg.contains(&format!("participant {away}"))),
            "{err:?}"
        );
        assert_eq!(session.m.state, MatchStateV1::Open);

        player_online(&mut session, player(2));
        start(&mut session, player(1), &[1, 2], at(6)).unwrap();
        assert_eq!(session.m.state, MatchStateV1::InProgress);
    }

    #[test]
    fn the_last_leave_counts_as_ended_but_an_ordinary_leave_does_not() {
        let mut session = open_lobby(2, 30);

        let effects = leave(&mut session, player(2), at(1)).unwrap();
        assert!(!ended(&session, &effects));
        let effects = leave(&mut session, player(1), at(2)).unwrap();
        assert!(effects.delete_match);
        assert_eq!(session.m.state, MatchStateV1::Open);
        assert!(ended(&session, &effects));
    }

    #[test]
    fn the_last_lobby_player_to_leave_closes_the_match_with_an_aborted_end() {
        let mut session = open_lobby(1, 30);
        let (participant_id, disconnects) = grace_of(&player_offline(&mut session, player(1)));

        let effects = grace_deadline(&mut session, participant_id, disconnects, at(40));
        assert!(effects.delete_match);
        assert_eq!(
            effects.changes,
            vec![
                MatchChangeV1::Left(player(1)),
                MatchChangeV1::Ended(MatchEndV1 { aborted: true })
            ]
        );

        let mut kicked = open_lobby(2, 30);
        let effects = kick(&mut kicked, player(1), player(2)).unwrap();
        assert!(!effects.delete_match);
        assert_eq!(effects.changes, vec![MatchChangeV1::Left(player(2))]);
        let effects = leave(&mut kicked, player(1), at(1)).unwrap();
        assert_eq!(
            effects.changes.last(),
            Some(&MatchChangeV1::Ended(MatchEndV1 { aborted: true }))
        );
    }

    fn placement(session: &Session, n: u8) -> Option<u16> {
        session.parts.iter().find(|part| part.player == player(n)).unwrap().placement
    }

    #[test]
    fn omitted_survivors_rank_above_scored_leavers() {
        let mut session = playing(turn_rules(4), 4);
        forfeit(&mut session, player(4), at(20)).unwrap();

        finish(&mut session, Ranking::Scores(&[(2, 10), (4, 99)]), at(30)).unwrap();
        assert_eq!(placement(&session, 2), Some(1));
        assert_eq!(placement(&session, 1), Some(2));
        assert_eq!(placement(&session, 3), Some(2));
        assert_eq!(placement(&session, 4), Some(3));
        assert_eq!(session.parts[3].score, Some(99));
    }

    #[test]
    fn explicit_placements_become_dense_with_survivors_first() {
        let mut session = playing(turn_rules(4), 4);
        forfeit(&mut session, player(1), at(20)).unwrap();

        finish(&mut session, Ranking::Placements(&[(1, 1), (2, 5), (3, 5), (4, 9)]), at(30)).unwrap();
        assert_eq!(placement(&session, 2), Some(1));
        assert_eq!(placement(&session, 3), Some(1));
        assert_eq!(placement(&session, 4), Some(2));
        assert_eq!(placement(&session, 1), Some(3));
        assert!(session.parts[1].winner && session.parts[2].winner);
        assert!(!session.parts[0].winner);
    }

    #[test]
    fn a_ranking_that_lists_a_participant_twice_is_rejected_and_changes_nothing() {
        let mut session = playing(turn_rules(2), 2);
        let before = session.clone();

        for ranking in [Ranking::Scores(&[(1, 5), (1, 6)]), Ranking::Placements(&[(2, 1), (2, 2)])] {
            let err = finish(&mut session, ranking, at(30)).unwrap_err().to_string();
            assert!(err.starts_with("E418") && err.contains("twice"), "{err}");
        }
        assert_eq!(session.m.state, MatchStateV1::InProgress);
        assert_eq!(session.parts, before.parts);
    }
}
