//! Lobbies, match lifecycle, turn deadlines and reconnect grace for SpacetimeDB modules.
//!
//! Add the service to a reducer context with [`MatchExt`] and call [`MatchService`] from your own reducers: the crate
//! ships no client reducers, so your module authorizes each call. The crate owns the match rows, the seats, the turn
//! order, the deadline scheduler and the views. Your module owns the game: its tables keyed by `match_id`, what a turn
//! does and when the game is over.
//!
//! - Every transition defers a [`MatchEventV1`] to your `stdb-signal` route, after the transition commits.
//! - Call [`MatchService::on_connect`] and [`MatchService::on_disconnect`] from your own lifecycle reducers.
//! - All tables are private. Clients read through the `vw_stdb_match_*` views.

mod core;
mod rows;
mod service;
mod types;
mod views;

pub use core::rank_by_score;
pub use rows::{
    DeadlineKindV1, GraceDeadlineV1, StdbMatchCodeV1, StdbMatchMembershipV1, StdbMatchOneshotDeadlineV1,
    StdbMatchParticipantV1, StdbMatchPresenceV1, StdbMatchTurnV1, StdbMatchV1, stdb_match_code_v1, stdb_match_membership_v1,
    stdb_match_oneshot_deadline_scheduled_v1, stdb_match_oneshot_deadline_v1, stdb_match_participant_v1,
    stdb_match_presence_v1, stdb_match_turn_v1, stdb_match_v1, vw_stdb_match_my_match_v1, vw_stdb_match_my_participants_v1,
    vw_stdb_match_my_turn_v1, vw_stdb_match_open_v1,
};
pub use service::{MatchExt, MatchService};
pub use types::{
    LeaveOutcome, MatchChangeV1, MatchEndV1, MatchEventV1, MatchId, MatchRulesV1, MatchStateV1, MissPolicyV1, ParticipantId,
    ParticipantStatusV1, Ranking, SeatOrder, StdbMatchListingV1, TurnChangeV1, TurnOutcome, VisibilityV1,
};
