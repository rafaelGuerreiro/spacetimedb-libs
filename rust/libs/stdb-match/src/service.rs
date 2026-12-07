use crate::{
    DeadlineKindV1, LeaveOutcome, MatchChangeV1, MatchEventV1, MatchId, MatchRulesV1, MatchStateV1, ParticipantId, Ranking,
    SeatOrder, StdbMatchCodeV1, StdbMatchIntervalDeadlineV1, StdbMatchMembershipV1, StdbMatchPresenceV1, StdbMatchTicketV1,
    TurnOutcome, VisibilityV1,
    core::{self, Effects, PresenceChange, Session},
    stdb_match_code_v1, stdb_match_interval_deadline_v1, stdb_match_membership_v1, stdb_match_participant_v1,
    stdb_match_presence_v1, stdb_match_ticket_v1, stdb_match_turn_v1, stdb_match_v1,
    types::validate_mode,
};
use spacetimedb::{ReducerContext, ScheduleAt, Table, Timestamp, rand::seq::SliceRandom};
use std::ops::Bound;
use stdb_error::{DbError, DbResult, ResultExt};
use stdb_signal::SignalExt;
use stdb_validate::{ValidationError, validate};

const CODE_LEN: usize = 8;
const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_ATTEMPTS: u32 = 5;

/// Adds [`MatchService`] to the reducer context.
pub trait MatchExt {
    /// The match service of this context.
    fn matches(&self) -> MatchService<'_>;
}

impl MatchExt for ReducerContext {
    fn matches(&self) -> MatchService<'_> {
        MatchService { ctx: self }
    }
}

/// Lobbies, matches and the queue. Every call that changes a match emits one [`MatchEventV1`] to the app's signal route,
/// inside the same transaction.
#[derive(Clone, Copy)]
pub struct MatchService<'a> {
    ctx: &'a ReducerContext,
}

impl MatchService<'_> {
    /// Creates a lobby with `host` as its first player. A private lobby gets a join code, read it from
    /// `vw_stdb_match_my_match_v1`.
    pub fn create(&self, host: spacetimedb::Identity, rules: MatchRulesV1, visibility: VisibilityV1) -> DbResult<MatchId> {
        rules.validate()?;
        core::ensure_free(self.membership(host).as_ref())?;
        let code = match visibility {
            VisibilityV1::Public => None,
            VisibilityV1::Private => Some(self.draw_code()?),
        };
        let (session, effects) = core::new_lobby(host, rules, visibility, code.clone(), self.ctx.timestamp);
        self.drop_ticket(host);
        let session = self.open_lobby(session, &effects, code)?;
        self.publish_event(&session, &effects.changes)?;
        Ok(session.m.match_id)
    }

    /// Joins a public open match.
    pub fn join(&self, player: spacetimedb::Identity, match_id: MatchId) -> DbResult<ParticipantId> {
        core::ensure_free(self.membership(player).as_ref())?;
        let mut session = self.load(match_id)?;
        let effects = core::join(&mut session, player, false, self.ctx.timestamp)?;
        self.drop_ticket(player);
        let session = self.commit(session, &effects)?;
        participant_of(&session, player)
    }

    /// Joins an open match with its join code.
    pub fn join_by_code(&self, player: spacetimedb::Identity, code: &str) -> DbResult<MatchId> {
        check_code(code)?;
        core::ensure_free(self.membership(player).as_ref())?;
        let row = self
            .ctx
            .db
            .stdb_match_code_v1()
            .code()
            .find(code.to_string())
            .ok_or_else(|| DbError::NotFound("no open match has that join code".to_string()))?;
        let mut session = self.load(row.match_id)?;
        let effects = core::join(&mut session, player, true, self.ctx.timestamp)?;
        self.drop_ticket(player);
        self.commit(session, &effects)?;
        Ok(row.match_id)
    }

    /// Leaves a lobby or an in-progress match. The last player to leave a lobby deletes it and the event ends with an
    /// aborted [`MatchChangeV1::Ended`].
    pub fn leave(&self, player: spacetimedb::Identity) -> DbResult<LeaveOutcome> {
        let mut session = self.active_session(player)?;
        let effects = core::leave(&mut session, player, self.ctx.timestamp)?;
        self.outcome(session, &effects)
    }

    /// Removes `player` from the lobby of `host`.
    pub fn kick(&self, host: spacetimedb::Identity, player: spacetimedb::Identity) -> DbResult<()> {
        let mut session = self.active_session(host)?;
        let effects = core::kick(&mut session, host, player)?;
        self.commit(session, &effects)?;
        Ok(())
    }

    /// Sets the ready flag of a lobby player.
    pub fn set_ready(&self, player: spacetimedb::Identity, ready: bool) -> DbResult<()> {
        let mut session = self.active_session(player)?;
        let effects = core::set_ready(&mut session, player, ready)?;
        self.commit(session, &effects)?;
        Ok(())
    }

    /// Starts the lobby of `host`. Turn-based matches begin turn 1 at seat 0.
    pub fn start(&self, host: spacetimedb::Identity, seat_order: SeatOrder) -> DbResult<()> {
        let session = self.active_session(host)?;
        let (session, effects) = self.start_session(session, host, seat_order)?;
        self.publish_event(&session, &effects.changes)
    }

    /// Puts `player` in the queue for `mode`. Queueing again with another mode switches the mode and keeps the place in
    /// line.
    pub fn enqueue(&self, player: spacetimedb::Identity, mode: &str) -> DbResult<()> {
        validate_mode(mode)?;
        core::ensure_free(self.membership(player).as_ref())?;
        let tickets = self.ctx.db.stdb_match_ticket_v1();
        if let Some(existing) = tickets.player().find(player) {
            tickets.player().update(StdbMatchTicketV1 {
                mode: mode.to_string(),
                ..existing
            });
            return Ok(());
        }
        tickets
            .try_insert(StdbMatchTicketV1 {
                player,
                mode: mode.to_string(),
                entered_at: self.ctx.timestamp,
                queue_order: 0,
            })
            .map_internal_ctx(format!("failed to queue player {player}"))?;
        Ok(())
    }

    /// Takes `player` out of the queue. Returns whether they were in it.
    pub fn dequeue(&self, player: spacetimedb::Identity) -> DbResult<bool> {
        Ok(self.ctx.db.stdb_match_ticket_v1().player().delete(player))
    }

    /// Matches queued players of `rules.mode` into started matches, oldest ticket first, `rules.capacity` players each.
    /// It reads the tickets once and only groups from that snapshot, so a route that requeues players cannot extend the
    /// call, and tickets added during the call wait for the next one. Each ticket is read again before its group is
    /// seated and skipped when it is gone, changed mode or the player is in a match (that ticket is deleted). Players
    /// beyond the last full group keep waiting. The seats are shuffled and every player counts as ready. Call it from your
    /// own reducer or interval.
    pub fn form_groups(&self, rules: &MatchRulesV1) -> DbResult<Vec<MatchId>> {
        rules.validate()?;
        let tickets = self.ctx.db.stdb_match_ticket_v1();
        let mut snapshot = core::queue_snapshot(tickets.mode().filter(&rules.mode).collect());
        let mut formed = Vec::new();
        while let Some(group) = core::next_group(&mut snapshot, usize::from(rules.capacity), |ticket| {
            self.ticket_is_waiting(ticket, &rules.mode)
        }) {
            let players: Vec<spacetimedb::Identity> = group.iter().map(|ticket| ticket.player).collect();
            for player in &players {
                tickets.player().delete(*player);
            }
            let (session, effects) = core::new_group(&players, rules.clone(), self.ctx.timestamp)?;
            let session = self.open_lobby(session, &effects, None)?;
            let (session, started) = self.start_session(session, players[0], SeatOrder::Shuffled)?;
            let changes = [effects.changes, started.changes].concat();
            self.publish_event(&session, &changes)?;
            formed.push(session.m.match_id);
        }
        Ok(formed)
    }

    fn ticket_is_waiting(&self, ticket: &StdbMatchTicketV1, mode: &str) -> bool {
        let tickets = self.ctx.db.stdb_match_ticket_v1();
        let Some(current) = tickets.player().find(ticket.player) else {
            return false;
        };
        if !core::is_same_ticket(ticket, &current, mode) {
            return false;
        }
        if self.membership(current.player).is_some_and(|row| row.active) {
            tickets.player().delete(current.player);
            return false;
        }
        true
    }

    /// Ends the turn of `player` and moves to the next player still in the match.
    pub fn end_turn(&self, player: spacetimedb::Identity) -> DbResult<TurnOutcome> {
        let mut session = self.active_session(player)?;
        let effects = core::end_turn(&mut session, player, self.ctx.timestamp)?;
        let session = self.commit(session, &effects)?;
        Ok(turn_outcome(&session))
    }

    /// Counts the turn of `player` as missed, as if its deadline passed.
    pub fn skip_turn(&self, player: spacetimedb::Identity) -> DbResult<TurnOutcome> {
        let mut session = self.active_session(player)?;
        let effects = core::skip_turn(&mut session, player, self.ctx.timestamp)?;
        let session = self.commit(session, &effects)?;
        Ok(turn_outcome(&session))
    }

    /// Makes `player` give up the match they are in.
    pub fn forfeit(&self, player: spacetimedb::Identity) -> DbResult<LeaveOutcome> {
        let mut session = self.active_session(player)?;
        let effects = core::forfeit(&mut session, player, self.ctx.timestamp)?;
        self.outcome(session, &effects)
    }

    /// Ends an in-progress match with results. Calling it again for an ended match does nothing, and only the first call
    /// writes results and emits the end event.
    pub fn finish(&self, match_id: MatchId, ranking: Ranking<'_>) -> DbResult<()> {
        let mut session = self.load(match_id)?;
        let effects = core::finish(&mut session, ranking, self.ctx.timestamp)?;
        self.commit(session, &effects)?;
        Ok(())
    }

    /// Ends a lobby or a match with no results, for example when the app failed to set the game up.
    pub fn abort(&self, match_id: MatchId) -> DbResult<()> {
        let mut session = self.load(match_id)?;
        let effects = core::abort(&mut session, self.ctx.timestamp);
        self.commit(session, &effects)?;
        Ok(())
    }

    /// Call from the app's `client_connected` reducer. The sender comes back to a seat they held while disconnected. It
    /// never runs the route, so a route error cannot reject a connection.
    pub fn on_connect(&self) -> DbResult<()> {
        let player = self.ctx.sender();
        let connection_id = self
            .ctx
            .connection_id()
            .ok_or_else(|| DbError::internal("client_connected ran without a connection id"))?;
        let presence = self.ctx.db.stdb_match_presence_v1();
        let others = presence.player().filter(player).count();
        presence
            .try_insert(StdbMatchPresenceV1 { connection_id, player })
            .map_internal_ctx(format!("failed to record connection {connection_id}"))?;
        if core::connected(others) != Some(PresenceChange::Online) {
            return Ok(());
        }
        let Some(membership) = self.membership(player).filter(|row| row.active) else {
            return Ok(());
        };
        let mut session = self.load(membership.match_id)?;
        let effects = core::player_online(&mut session, player);
        self.apply(session, &effects)?;
        Ok(())
    }

    /// Call from the app's `client_disconnected` reducer. A player goes offline with their last connection: their queue
    /// ticket is dropped and a lobby or in-progress player starts the reconnect grace. The deadline removes a lobby
    /// player, or forfeits an in-progress one, unless a new connection restores them first. It never runs the route, so
    /// a route error cannot undo the disconnect. The route runs when the deadline fires.
    pub fn on_disconnect(&self) -> DbResult<()> {
        let player = self.ctx.sender();
        let connection_id = self
            .ctx
            .connection_id()
            .ok_or_else(|| DbError::internal("client_disconnected ran without a connection id"))?;
        let presence = self.ctx.db.stdb_match_presence_v1();
        presence.connection_id().delete(connection_id);
        if core::disconnected(presence.player().filter(player).count()) != Some(PresenceChange::Offline) {
            return Ok(());
        }
        self.drop_ticket(player);
        let Some(membership) = self.membership(player).filter(|row| row.active) else {
            return Ok(());
        };
        let mut session = self.load(membership.match_id)?;
        let effects = core::player_offline(&mut session, player);
        self.apply(session, &effects)?;
        Ok(())
    }

    /// Deletes up to `limit` matches that ended before `before`, with their participants. Returns how many matches it
    /// deleted.
    pub fn prune_ended(&self, before: Timestamp, limit: u32) -> DbResult<u32> {
        if before <= Timestamp::UNIX_EPOCH || limit == 0 {
            return Ok(0);
        }
        let db = &self.ctx.db;
        let ended: Vec<MatchId> = db
            .stdb_match_v1()
            .ended_at()
            .filter((Bound::Excluded(Timestamp::UNIX_EPOCH), Bound::Excluded(before)))
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .map(|row| row.match_id)
            .collect();
        for match_id in &ended {
            self.delete_participants(*match_id);
            db.stdb_match_v1().match_id().delete(*match_id);
        }
        Ok(u32::try_from(ended.len()).unwrap_or(u32::MAX))
    }

    pub(crate) fn run_deadline(&self, job: &StdbMatchIntervalDeadlineV1) -> DbResult<()> {
        let db = &self.ctx.db;
        let Some(mut session) = self.try_load(job.match_id)? else {
            db.stdb_match_interval_deadline_v1().job_id().delete(job.job_id);
            return Ok(());
        };
        let now = self.ctx.timestamp;
        let effects = match job.kind {
            DeadlineKindV1::Turn(turn) => core::turn_deadline(&mut session, turn, now),
            DeadlineKindV1::Grace(grace) => core::grace_deadline(&mut session, grace.participant_id, grace.disconnects, now),
        };
        db.stdb_match_interval_deadline_v1().job_id().delete(job.job_id);
        if effects.changes.is_empty() {
            return Ok(());
        }
        self.commit(session, &effects)?;
        Ok(())
    }

    fn drop_ticket(&self, player: spacetimedb::Identity) {
        self.ctx.db.stdb_match_ticket_v1().player().delete(player);
    }

    fn open_lobby(&self, mut session: Session, effects: &Effects, code: Option<String>) -> DbResult<Session> {
        let db = &self.ctx.db;
        session.m = db
            .stdb_match_v1()
            .try_insert(session.m)
            .map_internal_ctx("failed to insert match")?;
        let match_id = session.m.match_id;
        for part in &mut session.parts {
            part.match_id = match_id;
        }
        if let Some(code) = code {
            db.stdb_match_code_v1()
                .try_insert(StdbMatchCodeV1 { code, match_id })
                .map_internal_ctx(format!("failed to insert the join code of match {match_id}"))?;
        }
        self.apply(session, effects)
    }

    fn start_session(
        &self,
        mut session: Session,
        host: spacetimedb::Identity,
        seat_order: SeatOrder,
    ) -> DbResult<(Session, Effects)> {
        let mut order: Vec<(Timestamp, ParticipantId)> = session
            .parts
            .iter()
            .map(|part| (part.joined_at, part.participant_id))
            .collect();
        order.sort();
        let mut order: Vec<ParticipantId> = order.into_iter().map(|(_, id)| id).collect();
        if seat_order == SeatOrder::Shuffled {
            order.shuffle(&mut self.ctx.rng());
        }
        let effects = core::start(&mut session, host, &order, self.ctx.timestamp)?;
        let session = self.apply(session, &effects)?;
        Ok((session, effects))
    }

    fn membership(&self, player: spacetimedb::Identity) -> Option<StdbMatchMembershipV1> {
        self.ctx.db.stdb_match_membership_v1().player().find(player)
    }

    fn active_session(&self, player: spacetimedb::Identity) -> DbResult<Session> {
        let membership = self
            .membership(player)
            .filter(|row| row.active)
            .ok_or_else(|| DbError::Forbidden(format!("player {player} is not in a match")))?;
        self.load(membership.match_id)
    }

    fn load(&self, match_id: MatchId) -> DbResult<Session> {
        self.try_load(match_id)?
            .ok_or_else(|| DbError::NotFound(format!("match {match_id} not found")))
    }

    fn try_load(&self, match_id: MatchId) -> DbResult<Option<Session>> {
        let db = &self.ctx.db;
        let Some(m) = db.stdb_match_v1().match_id().find(match_id) else {
            return Ok(None);
        };
        let mut parts: Vec<_> = db.stdb_match_participant_v1().match_id().filter(match_id).collect();
        parts.sort_by_key(|part| part.participant_id);
        Ok(Some(Session {
            m,
            parts,
            turn: db.stdb_match_turn_v1().match_id().find(match_id),
        }))
    }

    fn draw_code(&self) -> DbResult<String> {
        for _ in 0..CODE_ATTEMPTS {
            let code: String = (0..CODE_LEN)
                .map(|_| char::from(CODE_ALPHABET[usize::from(self.ctx.random::<u8>()) % CODE_ALPHABET.len()]))
                .collect();
            if self.ctx.db.stdb_match_code_v1().code().find(&code).is_none() {
                return Ok(code);
            }
        }
        Err(DbError::internal(format!(
            "failed to draw a free join code in {CODE_ATTEMPTS} attempts"
        )))
    }

    fn outcome(&self, session: Session, effects: &Effects) -> DbResult<LeaveOutcome> {
        let match_id = session.m.match_id;
        let session = self.commit(session, effects)?;
        Ok(LeaveOutcome {
            match_id,
            ended: core::ended(&session, effects),
            deleted: effects.delete_match,
        })
    }

    fn delete_participants(&self, match_id: MatchId) {
        let db = &self.ctx.db;
        let parts: Vec<_> = db.stdb_match_participant_v1().match_id().filter(match_id).collect();
        for part in parts {
            self.forget_membership(part.player, part.participant_id);
            db.stdb_match_participant_v1().participant_id().delete(part.participant_id);
        }
    }

    fn forget_membership(&self, player: spacetimedb::Identity, participant_id: ParticipantId) {
        let membership = self.ctx.db.stdb_match_membership_v1();
        if membership
            .player()
            .find(player)
            .is_some_and(|row| row.participant_id == participant_id)
        {
            membership.player().delete(player);
        }
    }

    fn drop_stale_deadlines(&self, session: &Session) {
        let deadlines = self.ctx.db.stdb_match_interval_deadline_v1();
        let stale: Vec<u64> = deadlines
            .match_id()
            .filter(session.m.match_id)
            .filter(|job| !core::is_current(&job.kind, session))
            .map(|job| job.job_id)
            .collect();
        for job_id in stale {
            deadlines.job_id().delete(job_id);
        }
    }

    fn commit(&self, session: Session, effects: &Effects) -> DbResult<Session> {
        let session = self.apply(session, effects)?;
        self.publish_event(&session, &effects.changes)?;
        Ok(session)
    }

    fn apply(&self, mut session: Session, effects: &Effects) -> DbResult<Session> {
        let db = &self.ctx.db;
        let match_id = session.m.match_id;
        for part in &effects.removed {
            self.forget_membership(part.player, part.participant_id);
            db.stdb_match_participant_v1().participant_id().delete(part.participant_id);
        }
        if let Some(code) = &effects.dropped_code {
            db.stdb_match_code_v1().code().delete(code);
        }
        if effects.delete_match {
            self.drop_stale_deadlines(&session);
            db.stdb_match_turn_v1().match_id().delete(match_id);
            db.stdb_match_v1().match_id().delete(match_id);
            return Ok(session);
        }

        db.stdb_match_v1().match_id().update(session.m.clone());
        self.write_participants(&mut session)?;
        self.write_turn(&session);
        self.drop_stale_deadlines(&session);
        for (interval, kind) in &effects.deadlines {
            db.stdb_match_interval_deadline_v1()
                .try_insert(StdbMatchIntervalDeadlineV1 {
                    job_id: 0,
                    scheduled_at: ScheduleAt::Interval((*interval).into()),
                    match_id,
                    kind: *kind,
                })
                .map_internal_ctx(format!("failed to schedule a deadline for match {match_id}"))?;
        }
        Ok(session)
    }

    fn write_participants(&self, session: &mut Session) -> DbResult<()> {
        let db = &self.ctx.db;
        let ended = session.m.state == MatchStateV1::Ended;
        let match_id = session.m.match_id;
        for part in &mut session.parts {
            if part.participant_id == 0 {
                core::ensure_free(self.membership(part.player).as_ref())?;
                *part = db
                    .stdb_match_participant_v1()
                    .try_insert(part.clone())
                    .map_internal_ctx(format!("failed to seat player {} in match {match_id}", part.player))?;
                self.write_membership(part.player, match_id, part.participant_id, true)?;
                continue;
            }
            db.stdb_match_participant_v1().participant_id().update(part.clone());
            if ended || !core::in_play(part) {
                self.release_membership(part.player, part.participant_id);
            }
        }
        Ok(())
    }

    fn write_membership(
        &self,
        player: spacetimedb::Identity,
        match_id: MatchId,
        participant_id: ParticipantId,
        active: bool,
    ) -> DbResult<()> {
        let table = self.ctx.db.stdb_match_membership_v1();
        let row = StdbMatchMembershipV1 {
            player,
            match_id,
            participant_id,
            active,
        };
        if table.player().find(player).is_some() {
            table.player().update(row);
            return Ok(());
        }
        table
            .try_insert(row)
            .map_internal_ctx(format!("failed to record the membership of player {player}"))?;
        Ok(())
    }

    fn release_membership(&self, player: spacetimedb::Identity, participant_id: ParticipantId) {
        let table = self.ctx.db.stdb_match_membership_v1();
        let Some(row) = table
            .player()
            .find(player)
            .filter(|row| row.active && row.participant_id == participant_id)
        else {
            return;
        };
        table.player().update(StdbMatchMembershipV1 { active: false, ..row });
    }

    fn write_turn(&self, session: &Session) {
        let table = self.ctx.db.stdb_match_turn_v1();
        let match_id = session.m.match_id;
        let Some(turn) = &session.turn else {
            table.match_id().delete(match_id);
            return;
        };
        if table.match_id().find(match_id).is_some() {
            table.match_id().update(turn.clone());
            return;
        }
        table.insert(turn.clone());
    }

    fn publish_event(&self, session: &Session, changes: &[MatchChangeV1]) -> DbResult<()> {
        if changes.is_empty() {
            return Ok(());
        }
        self.ctx.emit(MatchEventV1 {
            match_id: session.m.match_id,
            changes: changes.to_vec(),
        })
    }
}

fn participant_of(session: &Session, player: spacetimedb::Identity) -> DbResult<ParticipantId> {
    session
        .parts
        .iter()
        .find(|part| part.player == player)
        .map(|part| part.participant_id)
        .ok_or_else(|| DbError::internal(format!("player {player} has no seat in match {}", session.m.match_id)))
}

fn turn_outcome(session: &Session) -> TurnOutcome {
    match &session.turn {
        Some(turn) if session.m.state != MatchStateV1::Ended => TurnOutcome::Next {
            turn: turn.turn,
            player: turn.player,
            deadline: turn.deadline,
        },
        _ => TurnOutcome::MatchEnded,
    }
}

fn check_code(code: &str) -> DbResult<()> {
    validate().string().name("code").range(CODE_LEN..=CODE_LEN).validate(code)?;
    if code.bytes().all(|byte| CODE_ALPHABET.contains(&byte)) {
        return Ok(());
    }
    Err(ValidationError::invalid_format("code"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_codes_are_checked_for_length_and_alphabet() {
        assert!(check_code("ABCD2345").is_ok());
        assert!(check_code("ABCD234").unwrap_err().to_string().contains("code"));
        assert!(check_code("ABCD234I").unwrap_err().to_string().contains("invalid format"));
        assert!(check_code("abcd2345").is_err());
    }
}
