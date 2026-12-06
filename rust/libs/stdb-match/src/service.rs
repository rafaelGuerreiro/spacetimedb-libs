use crate::{
    DeadlineKindV1, LeaveOutcome, MatchEventV1, MatchId, MatchRulesV1, MatchStateV1, ParticipantId, Ranking, SeatOrder,
    StdbMatchCodeV1, StdbMatchMembershipV1, StdbMatchOneshotDeadlineV1, StdbMatchPresenceV1, TurnOutcome, VisibilityV1,
    core::{self, Effects, PresenceChange, Session},
    stdb_match_code_v1, stdb_match_membership_v1, stdb_match_oneshot_deadline_v1, stdb_match_participant_v1,
    stdb_match_presence_v1, stdb_match_turn_v1, stdb_match_v1,
};
use spacetimedb::{ReducerContext, Table, Timestamp, rand::seq::SliceRandom};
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

/// Lobbies and matches. Every call that changes a match defers one [`MatchEventV1`] to the app's signal route.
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
        let (mut session, effects) = core::new_lobby(host, rules, visibility, code.clone(), self.ctx.timestamp);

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
        self.apply(session, &effects)?;
        Ok(match_id)
    }

    /// Joins a public open match.
    pub fn join(&self, player: spacetimedb::Identity, match_id: MatchId) -> DbResult<ParticipantId> {
        core::ensure_free(self.membership(player).as_ref())?;
        let mut session = self.load(match_id)?;
        let effects = core::join(&mut session, player, false, self.ctx.timestamp)?;
        let session = self.apply(session, &effects)?;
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
        self.apply(session, &effects)?;
        Ok(row.match_id)
    }

    /// Leaves a lobby or an in-progress match. The last player to leave a lobby deletes it.
    pub fn leave(&self, player: spacetimedb::Identity) -> DbResult<LeaveOutcome> {
        let mut session = self.active_session(player)?;
        let effects = core::leave(&mut session, player, self.ctx.timestamp)?;
        self.outcome(session, &effects)
    }

    /// Removes `player` from the lobby of `host`.
    pub fn kick(&self, host: spacetimedb::Identity, player: spacetimedb::Identity) -> DbResult<()> {
        let mut session = self.active_session(host)?;
        let effects = core::kick(&mut session, host, player)?;
        self.apply(session, &effects)?;
        Ok(())
    }

    /// Sets the ready flag of a lobby player.
    pub fn set_ready(&self, player: spacetimedb::Identity, ready: bool) -> DbResult<()> {
        let mut session = self.active_session(player)?;
        let effects = core::set_ready(&mut session, player, ready)?;
        self.apply(session, &effects)?;
        Ok(())
    }

    /// Starts the lobby of `host`. Turn-based matches begin turn 1 at seat 0.
    pub fn start(&self, host: spacetimedb::Identity, seat_order: SeatOrder) -> DbResult<()> {
        let mut session = self.active_session(host)?;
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
        self.apply(session, &effects)?;
        Ok(())
    }

    /// Ends the turn of `player` and moves to the next player still in the match.
    pub fn end_turn(&self, player: spacetimedb::Identity) -> DbResult<TurnOutcome> {
        let mut session = self.active_session(player)?;
        let effects = core::end_turn(&mut session, player, self.ctx.timestamp)?;
        let session = self.apply(session, &effects)?;
        Ok(turn_outcome(&session))
    }

    /// Counts the turn of `player` as missed, as if its deadline passed.
    pub fn skip_turn(&self, player: spacetimedb::Identity) -> DbResult<TurnOutcome> {
        let mut session = self.active_session(player)?;
        let effects = core::skip_turn(&mut session, player, self.ctx.timestamp)?;
        let session = self.apply(session, &effects)?;
        Ok(turn_outcome(&session))
    }

    /// Makes `player` give up the match they are in.
    pub fn forfeit(&self, player: spacetimedb::Identity) -> DbResult<LeaveOutcome> {
        let mut session = self.active_session(player)?;
        let effects = core::forfeit(&mut session, player, self.ctx.timestamp)?;
        self.outcome(session, &effects)
    }

    /// Ends an in-progress match with results. Calling it again for an ended match does nothing, and only the first call
    /// writes results and defers the end event.
    pub fn finish(&self, match_id: MatchId, ranking: Ranking<'_>) -> DbResult<()> {
        let mut session = self.load(match_id)?;
        let effects = core::finish(&mut session, ranking, self.ctx.timestamp)?;
        self.apply(session, &effects)?;
        Ok(())
    }

    /// Ends a lobby or a match with no results, for example when the app failed to set the game up.
    pub fn abort(&self, match_id: MatchId) -> DbResult<()> {
        let mut session = self.load(match_id)?;
        let effects = core::abort(&mut session, self.ctx.timestamp);
        self.apply(session, &effects)?;
        Ok(())
    }

    /// Call from the app's `client_connected` reducer. The sender comes back to a seat they held while disconnected.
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

    /// Call from the app's `client_disconnected` reducer. A player goes offline with their last connection: a lobby
    /// player leaves, an in-progress player starts the reconnect grace or forfeits when there is none.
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
        let Some(membership) = self.membership(player).filter(|row| row.active) else {
            return Ok(());
        };
        let mut session = self.load(membership.match_id)?;
        let effects = core::player_offline(&mut session, player, self.ctx.timestamp)?;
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

    pub(crate) fn run_deadline(&self, job: &StdbMatchOneshotDeadlineV1) -> DbResult<()> {
        let Some(mut session) = self.try_load(job.match_id)? else {
            return Ok(());
        };
        let now = self.ctx.timestamp;
        let effects = match job.kind {
            DeadlineKindV1::Turn(turn) => core::turn_deadline(&mut session, turn, now),
            DeadlineKindV1::Grace(grace) => core::grace_deadline(&mut session, grace.participant_id, grace.disconnects, now),
        };
        if effects.changes.is_empty() {
            return Ok(());
        }
        self.apply(session, &effects)?;
        Ok(())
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
        let session = self.apply(session, effects)?;
        Ok(LeaveOutcome {
            match_id,
            ended: session.m.state == MatchStateV1::Ended,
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

    fn clear_deadlines(&self, match_id: MatchId) {
        let deadlines = self.ctx.db.stdb_match_oneshot_deadline_v1();
        let jobs: Vec<u64> = deadlines.match_id().filter(match_id).map(|job| job.job_id).collect();
        for job_id in jobs {
            deadlines.job_id().delete(job_id);
        }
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
            self.clear_deadlines(match_id);
            db.stdb_match_turn_v1().match_id().delete(match_id);
            db.stdb_match_v1().match_id().delete(match_id);
            return Ok(session);
        }

        if !effects.changes.is_empty() {
            session.m.event_seq += 1;
        }
        db.stdb_match_v1().match_id().update(session.m.clone());
        self.write_participants(&mut session)?;
        self.write_turn(&session);
        if session.m.state == MatchStateV1::Ended {
            self.clear_deadlines(match_id);
        }
        for (at, kind) in &effects.deadlines {
            db.stdb_match_oneshot_deadline_v1()
                .try_insert(StdbMatchOneshotDeadlineV1 {
                    job_id: 0,
                    scheduled_at: (*at).into(),
                    match_id,
                    kind: *kind,
                })
                .map_internal_ctx(format!("failed to schedule a deadline for match {match_id}"))?;
        }
        self.publish_event(&session, effects)?;
        Ok(session)
    }

    fn write_participants(&self, session: &mut Session) -> DbResult<()> {
        let db = &self.ctx.db;
        let ended = session.m.state == MatchStateV1::Ended;
        let match_id = session.m.match_id;
        for part in &mut session.parts {
            if part.participant_id == 0 {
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

    /// The one place that decides how the app hears about a transition. It defers the event, so the handler runs after
    /// this transaction commits and cannot roll it back. To run it inside the transaction instead, emit it here.
    fn publish_event(&self, session: &Session, effects: &Effects) -> DbResult<()> {
        if effects.changes.is_empty() {
            return Ok(());
        }
        self.ctx.defer(MatchEventV1 {
            match_id: session.m.match_id,
            seq: session.m.event_seq,
            changes: effects.changes.clone(),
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
