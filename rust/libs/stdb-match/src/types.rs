use spacetimedb::{Identity, SpacetimeType, Timestamp};
use stdb_error::DbResult;
use stdb_signal::DeferredSignal;
use stdb_validate::{ValidationError, validate};

/// Id of a match.
pub type MatchId = u64;
/// Id of one player's seat in one match.
pub type ParticipantId = u64;

const MAX_MODE_LEN: usize = 64;

/// What happens when a player reaches the miss limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, SpacetimeType)]
pub enum MissPolicyV1 {
    /// The player forfeits and the match goes on. This is the default.
    #[default]
    Forfeit,
    /// The whole match ends.
    EndMatch,
}

/// Who can find a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, SpacetimeType)]
pub enum VisibilityV1 {
    /// Listed while open, joined by id.
    Public,
    /// Not listed, joined with its join code.
    Private,
}

/// Where a match is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, SpacetimeType)]
pub enum MatchStateV1 {
    /// A lobby: players join, leave and get ready.
    Open,
    /// Started: turns and deadlines run.
    InProgress,
    /// Finished or aborted. The rows stay until pruned.
    Ended,
}

/// Where a participant is in a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, SpacetimeType)]
pub enum ParticipantStatusV1 {
    /// Playing and connected.
    Active,
    /// Playing, but every connection dropped. The seat is kept until the grace deadline.
    Disconnected,
    /// Left an in-progress match on their own.
    Left,
    /// Gave up, missed too many turns or stayed disconnected past the grace period.
    Forfeited,
}

/// How seats are assigned when a match starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatOrder {
    /// Random order from the reducer RNG.
    Shuffled,
    /// Join order.
    AsJoined,
}

/// Final results given to `finish`.
#[derive(Debug, Clone, Copy)]
pub enum Ranking<'a> {
    /// Scores, high first. Ties share a placement and players who left rank after the others.
    Scores(&'a [(ParticipantId, i64)]),
    /// Placements decided by the app, 1 is the winner.
    Placements(&'a [(ParticipantId, u16)]),
}

/// Per-match rules. They are copied into the match row, so changing the app's defaults never changes a running match.
#[derive(Debug, Clone, PartialEq, Eq, SpacetimeType)]
pub struct MatchRulesV1 {
    /// App key, 1 to 64 characters, such as `"duel"` or `"ranked"`.
    pub mode: String,
    /// Max participants.
    pub capacity: u16,
    /// Participants needed to start.
    pub min_players: u16,
    /// Start needs every participant ready.
    pub require_ready: bool,
    /// The match has a current turn that moves between seats.
    pub turn_based: bool,
    /// Seconds a turn lasts. `None` is an untimed turn. Needs `turn_based`.
    pub turn_seconds: Option<u32>,
    /// Consecutive missed turns before `miss_policy` applies. Needs `turn_based`.
    pub miss_limit: Option<u16>,
    /// What reaching `miss_limit` does.
    pub miss_policy: MissPolicyV1,
    /// Seconds a disconnected player keeps their seat. 0 forfeits at the last disconnect.
    pub reconnect_grace_seconds: u32,
    /// The match ends when the players still in it drop below this.
    pub end_below_active: u16,
}

impl MatchRulesV1 {
    /// Rules for `mode` with room for `capacity` players: it starts at two players, needs no ready check, has no turns
    /// and forfeits a player at the last disconnect.
    pub fn new(mode: impl Into<String>, capacity: u16) -> Self {
        Self {
            mode: mode.into(),
            capacity,
            min_players: capacity.min(2),
            require_ready: false,
            turn_based: false,
            turn_seconds: None,
            miss_limit: None,
            miss_policy: MissPolicyV1::default(),
            reconnect_grace_seconds: 0,
            end_below_active: capacity.min(2),
        }
    }

    /// Checks the bounds and the rules that depend on each other.
    #[must_use = "a validation result must be checked"]
    pub fn validate(&self) -> DbResult<()> {
        validate()
            .string()
            .name("rules.mode")
            .range(1..=MAX_MODE_LEN)
            .no_control()
            .validate(&self.mode)?;
        validate()
            .number()
            .name("rules.capacity")
            .min(1_u16)
            .validate(self.capacity)?;
        validate()
            .number()
            .name("rules.min_players")
            .range(1..=self.capacity)
            .validate(self.min_players)?;
        validate()
            .number()
            .name("rules.end_below_active")
            .max(self.capacity)
            .validate(self.end_below_active)?;
        validate()
            .number()
            .name("rules.turn_seconds")
            .min(1_u32)
            .optional()
            .validate(self.turn_seconds)?;
        validate()
            .number()
            .name("rules.miss_limit")
            .min(1_u16)
            .optional()
            .validate(self.miss_limit)?;
        if !self.turn_based && (self.turn_seconds.is_some() || self.miss_limit.is_some()) {
            return Err(ValidationError::field_invalid(
                "rules.turn_based",
                "must be set when turn_seconds or miss_limit is set",
            ));
        }
        Ok(())
    }
}

/// A turn and its player, inside a [`MatchChangeV1`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, SpacetimeType)]
pub struct TurnChangeV1 {
    /// The turn number, starting at 1.
    pub turn: u32,
    /// The player the turn belongs to.
    pub player: Identity,
}

/// How a match ended, inside a [`MatchChangeV1`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, SpacetimeType)]
pub struct MatchEndV1 {
    /// True when it ended with no results.
    pub aborted: bool,
}

/// One thing that happened to a match. A [`MatchEventV1`] carries them in order.
#[derive(Debug, Clone, PartialEq, Eq, SpacetimeType)]
pub enum MatchChangeV1 {
    /// A player entered the lobby.
    Joined(Identity),
    /// A player left, or was removed from, the lobby or the match.
    Left(Identity),
    /// The lobby became an in-progress match.
    Started,
    /// A player's last connection dropped and the grace period began.
    Disconnected(Identity),
    /// A disconnected player came back inside the grace period.
    Reconnected(Identity),
    /// A player gave up, missed too many turns or ran out of grace.
    Forfeited(Identity),
    /// A new turn began.
    TurnChanged(TurnChangeV1),
    /// A turn deadline passed or the turn was skipped. The player is the one who missed it.
    TurnTimedOut(TurnChangeV1),
    /// The match ended.
    Ended(MatchEndV1),
}

/// Deferred to the app's signal route after each transition commits. The rows are the source of truth: the event only
/// says that something changed, so a handler must be idempotent and can rebuild what it missed from the rows.
#[derive(Debug, Clone, PartialEq, Eq, SpacetimeType)]
pub struct MatchEventV1 {
    /// The match.
    pub match_id: MatchId,
    /// Per-match counter, one more for every event of that match. Due events run in no guaranteed order: use it to
    /// tell which is newer.
    pub seq: u64,
    /// What changed, in order.
    pub changes: Vec<MatchChangeV1>,
}

impl DeferredSignal for MatchEventV1 {
    const NAME: &'static str = "stdb_match.event.v1";
}

/// What the match looks like after a turn moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    /// The next turn began.
    Next {
        /// The turn number.
        turn: u32,
        /// Whose turn it is.
        player: Identity,
        /// When the turn times out, if it is timed.
        deadline: Option<Timestamp>,
    },
    /// The match ended.
    MatchEnded,
}

/// What leaving or forfeiting did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaveOutcome {
    /// The match the player left.
    pub match_id: MatchId,
    /// The match ended because of it.
    pub ended: bool,
    /// The lobby was empty and its rows were deleted.
    pub deleted: bool,
}

/// A public open match as the listing shows it. It never carries the join code.
#[derive(Debug, Clone, PartialEq, Eq, SpacetimeType)]
pub struct StdbMatchListingV1 {
    /// The match.
    pub match_id: MatchId,
    /// The app key from the rules.
    pub mode: String,
    /// The player who created or inherited the lobby.
    pub host: Option<Identity>,
    /// Players in the lobby.
    pub players: u32,
    /// The rules the match will run under.
    pub rules: MatchRulesV1,
    /// When the lobby was created.
    pub created_at: Timestamp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_new_is_valid_and_dependent_rules_are_checked() {
        let rules = MatchRulesV1::new("duel", 2);
        assert!(rules.validate().is_ok());

        let mut timed = rules.clone();
        timed.turn_seconds = Some(30);
        assert!(timed.validate().unwrap_err().to_string().contains("rules.turn_based"));

        timed.turn_based = true;
        assert!(timed.validate().is_ok());

        let mut bad = rules.clone();
        bad.min_players = 3;
        assert!(bad.validate().unwrap_err().to_string().contains("rules.min_players"));

        let mut empty = rules;
        empty.mode.clear();
        assert!(empty.validate().unwrap_err().to_string().contains("rules.mode"));
    }
}
