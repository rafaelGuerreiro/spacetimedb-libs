use crate::{
    MatchStateV1, StdbMatchListingV1, StdbMatchMembershipV1, StdbMatchParticipantV1, StdbMatchTurnV1, StdbMatchV1,
    rows::{stdb_match_membership_v1__view, stdb_match_participant_v1__view, stdb_match_turn_v1__view, stdb_match_v1__view},
};
use spacetimedb::{AnonymousViewContext, ViewContext};

/// A player sees a live match through an active membership only. After the match ended, a player who left can still read
/// the results through the membership they kept.
pub(crate) fn can_see(membership: &StdbMatchMembershipV1, state: MatchStateV1) -> bool {
    membership.active || state == MatchStateV1::Ended
}

fn visible_match(ctx: &ViewContext) -> Option<StdbMatchV1> {
    let membership = ctx.db.stdb_match_membership_v1().player().find(ctx.sender())?;
    ctx.db
        .stdb_match_v1()
        .match_id()
        .find(membership.match_id)
        .filter(|row| can_see(&membership, row.state))
}

pub(crate) fn my_match(ctx: &ViewContext) -> Option<StdbMatchV1> {
    visible_match(ctx)
}

pub(crate) fn my_participants(ctx: &ViewContext) -> Vec<StdbMatchParticipantV1> {
    let Some(row) = visible_match(ctx) else {
        return Vec::new();
    };
    ctx.db.stdb_match_participant_v1().match_id().filter(row.match_id).collect()
}

pub(crate) fn my_turn(ctx: &ViewContext) -> Option<StdbMatchTurnV1> {
    let row = visible_match(ctx)?;
    ctx.db.stdb_match_turn_v1().match_id().find(row.match_id)
}

pub(crate) fn open_listing(ctx: &AnonymousViewContext) -> Vec<StdbMatchListingV1> {
    ctx.db
        .stdb_match_v1()
        .listing()
        .filter(true)
        .map(|row| StdbMatchListingV1 {
            players: u32::try_from(ctx.db.stdb_match_participant_v1().match_id().filter(row.match_id).count())
                .unwrap_or(u32::MAX),
            match_id: row.match_id,
            mode: row.mode,
            host: row.host,
            rules: row.rules,
            created_at: row.created_at,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetimedb::Identity;

    fn membership(active: bool) -> StdbMatchMembershipV1 {
        StdbMatchMembershipV1 {
            player: Identity::from_byte_array([1; 32]),
            match_id: 1,
            participant_id: 1,
            active,
        }
    }

    #[test]
    fn a_player_who_left_sees_the_match_only_after_it_ended() {
        for state in [MatchStateV1::Open, MatchStateV1::InProgress] {
            assert!(can_see(&membership(true), state));
            assert!(!can_see(&membership(false), state));
        }
        assert!(can_see(&membership(true), MatchStateV1::Ended));
        assert!(can_see(&membership(false), MatchStateV1::Ended));
    }
}
