use spacetimedb::SpacetimeType;

/// A reconnect deadline: the grace of one participant, as of one disconnect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, SpacetimeType)]
pub struct GraceDeadlineV1 {
    /// The participant that disconnected.
    pub participant_id: u64,
    /// The participant's disconnect count when the grace began.
    pub disconnects: u32,
}

/// What a deadline row asks the reducer to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, SpacetimeType)]
pub enum DeadlineKindV1 {
    /// The turn with this number timed out.
    Turn(u32),
    /// The reconnect grace of a participant ran out.
    Grace(GraceDeadlineV1),
}

#[expect(
    unused_qualifications,
    missing_docs,
    reason = "the table, reducer and view macros generate undocumented items with fully qualified paths that the lints blame on the attribute"
)]
mod table {
    use super::DeadlineKindV1;
    use crate::{MatchExt, MatchRulesV1, MatchStateV1, ParticipantStatusV1, StdbMatchListingV1, VisibilityV1, views};
    use spacetimedb::{
        AnonymousViewContext, ConnectionId, Identity, ReducerContext, ScheduleAt, Timestamp, ViewContext, reducer, table, view,
    };
    use stdb_error::DbResult;
    use stdb_validate::ValidateExt;

    /// A lobby or a match. One row for its whole life.
    #[table(accessor = stdb_match_v1, name = "stdb_match_v1", private, cache_policy = required_on_disk)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct StdbMatchV1 {
        /// Id of the match.
        #[primary_key]
        #[auto_inc]
        pub match_id: u64,
        /// Copied from the rules, to list by mode.
        #[index(btree)]
        pub mode: String,
        /// The rules the match runs under.
        pub rules: MatchRulesV1,
        /// Open, in progress or ended.
        pub state: MatchStateV1,
        /// Public or private.
        pub visibility: VisibilityV1,
        /// True while the match is public and open: the listing reads this index.
        #[index(btree)]
        pub listing: bool,
        /// The code of a private open match. Shown only to its members.
        pub join_code: Option<String>,
        /// The player who can kick and start. It moves to the longest-present player when the host leaves.
        pub host: Option<Identity>,
        /// When the lobby was created.
        pub created_at: Timestamp,
        /// When the match started.
        pub started_at: Option<Timestamp>,
        /// When the match ended, or the epoch while it has not. A plain timestamp because only those can be indexed.
        #[index(btree)]
        pub ended_at: Timestamp,
    }

    /// One player's seat in one match, and their result once it ended.
    #[table(accessor = stdb_match_participant_v1, name = "stdb_match_participant_v1", private, cache_policy = required_on_disk)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct StdbMatchParticipantV1 {
        /// Id of the seat.
        #[primary_key]
        #[auto_inc]
        pub participant_id: u64,
        /// The match.
        #[index(btree)]
        pub match_id: u64,
        /// The player.
        pub player: Identity,
        /// Position in the turn order.
        pub seat: u16,
        /// Ready for the start.
        pub ready: bool,
        /// Where the player is in the match.
        pub status: ParticipantStatusV1,
        /// Consecutive turns missed.
        pub misses: u16,
        /// How many times the player disconnected. A grace deadline only counts if this has not moved.
        pub disconnects: u32,
        /// When the player left or forfeited.
        pub left_at: Option<Timestamp>,
        /// When the player joined.
        pub joined_at: Timestamp,
        /// The score, once the match ended with scores.
        pub score: Option<i64>,
        /// The placement, once the match ended with results. 1 is the winner.
        pub placement: Option<u16>,
        /// Placed first.
        pub winner: bool,
    }

    /// One row per live connection. A player is online while any row remains.
    #[table(accessor = stdb_match_presence_v1, name = "stdb_match_presence_v1", private, cache_policy = required_on_disk)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct StdbMatchPresenceV1 {
        /// The connection.
        #[primary_key]
        pub connection_id: ConnectionId,
        /// Whose connection it is.
        #[index(btree)]
        pub player: Identity,
    }

    /// The match a player is in, or was in last.
    #[table(accessor = stdb_match_membership_v1, name = "stdb_match_membership_v1", private, cache_policy = required_on_disk)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct StdbMatchMembershipV1 {
        /// The player.
        #[primary_key]
        pub player: Identity,
        /// The match.
        pub match_id: u64,
        /// The player's seat.
        pub participant_id: u64,
        /// True while the player is in an open or in-progress match.
        pub active: bool,
    }

    /// The current turn of a turn-based match.
    #[table(accessor = stdb_match_turn_v1, name = "stdb_match_turn_v1", private, cache_policy = required_on_disk)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct StdbMatchTurnV1 {
        /// The match.
        #[primary_key]
        pub match_id: u64,
        /// Turn number, starting at 1.
        pub turn: u32,
        /// The seat that plays.
        pub seat: u16,
        /// The player that plays.
        pub player: Identity,
        /// When the turn began.
        pub started_at: Timestamp,
        /// When the turn times out.
        pub deadline: Option<Timestamp>,
    }

    /// The join code of a private open match. The code is an unlisted link, not access control.
    #[table(accessor = stdb_match_code_v1, name = "stdb_match_code_v1", private, cache_policy = required_on_disk)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct StdbMatchCodeV1 {
        /// The code.
        #[primary_key]
        pub code: String,
        /// The match.
        pub match_id: u64,
    }

    /// A player waiting in the queue for a match of their mode.
    #[table(accessor = stdb_match_ticket_v1, name = "stdb_match_ticket_v1", private, cache_policy = required_on_disk)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct StdbMatchTicketV1 {
        /// The player. One ticket per player.
        #[primary_key]
        pub player: Identity,
        /// The mode the player waits for.
        #[index(btree)]
        pub mode: String,
        /// When the player first queued. Switching mode keeps it.
        pub entered_at: Timestamp,
        /// Place in line, rising with every new ticket and kept when the mode changes. Tickets made in one reducer share
        /// a timestamp, so this decides who is first.
        #[unique]
        #[auto_inc]
        pub queue_order: u64,
    }

    /// A turn deadline or a reconnect deadline. An interval row stays after its reducer runs, even when the reducer fails,
    /// so a failed transition runs again one interval later. The reducer deletes the row once it is done with it.
    #[table(
        accessor = stdb_match_interval_deadline_v1,
        name = "stdb_match_interval_deadline_v1",
        private,
        cache_policy = required_on_disk,
        scheduled(stdb_match_interval_deadline_run_v1)
    )]
    #[derive(Debug, Clone, PartialEq)]
    pub struct StdbMatchIntervalDeadlineV1 {
        /// Id of the job row.
        #[primary_key]
        #[auto_inc]
        pub job_id: u64,
        /// When the deadline fires.
        pub scheduled_at: ScheduleAt,
        /// The match.
        #[index(btree)]
        pub match_id: u64,
        /// What to check when it fires.
        pub kind: DeadlineKindV1,
    }

    /// Applies a deadline if it is still current and deletes its row. A failure leaves the row for the next interval.
    #[reducer(name = "stdb_match_interval_deadline_run_v1")]
    pub fn stdb_match_interval_deadline_run_v1(ctx: &ReducerContext, job: StdbMatchIntervalDeadlineV1) -> DbResult<()> {
        ctx.require_internal_access()?;
        ctx.matches().run_deadline(&job)
    }

    /// The match the caller is in, or was in last, with its join code.
    #[view(accessor = vw_stdb_match_my_match_v1, name = "vw_stdb_match_my_match_v1", public)]
    pub fn vw_stdb_match_my_match_v1(ctx: &ViewContext) -> Option<StdbMatchV1> {
        views::my_match(ctx)
    }

    /// The seats of the caller's match.
    #[view(accessor = vw_stdb_match_my_participants_v1, name = "vw_stdb_match_my_participants_v1", public)]
    pub fn vw_stdb_match_my_participants_v1(ctx: &ViewContext) -> Vec<StdbMatchParticipantV1> {
        views::my_participants(ctx)
    }

    /// The current turn of the caller's match.
    #[view(accessor = vw_stdb_match_my_turn_v1, name = "vw_stdb_match_my_turn_v1", public)]
    pub fn vw_stdb_match_my_turn_v1(ctx: &ViewContext) -> Option<StdbMatchTurnV1> {
        views::my_turn(ctx)
    }

    /// Public open matches, without join codes.
    #[view(accessor = vw_stdb_match_open_v1, name = "vw_stdb_match_open_v1", public)]
    pub fn vw_stdb_match_open_v1(ctx: &AnonymousViewContext) -> Vec<StdbMatchListingV1> {
        views::open_listing(ctx)
    }
}

pub use table::{
    StdbMatchCodeV1, StdbMatchIntervalDeadlineV1, StdbMatchMembershipV1, StdbMatchParticipantV1, StdbMatchPresenceV1,
    StdbMatchTicketV1, StdbMatchTurnV1, StdbMatchV1, stdb_match_code_v1, stdb_match_interval_deadline_run_v1,
    stdb_match_interval_deadline_v1, stdb_match_membership_v1, stdb_match_participant_v1, stdb_match_presence_v1,
    stdb_match_ticket_v1, stdb_match_turn_v1, stdb_match_v1, vw_stdb_match_my_match_v1, vw_stdb_match_my_participants_v1,
    vw_stdb_match_my_turn_v1, vw_stdb_match_open_v1,
};

pub(crate) use table::{
    stdb_match_membership_v1__view, stdb_match_participant_v1__view, stdb_match_turn_v1__view, stdb_match_v1__view,
};
