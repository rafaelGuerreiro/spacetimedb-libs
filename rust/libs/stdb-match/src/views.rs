use crate::{
    StdbMatchListingV1, StdbMatchParticipantV1, StdbMatchTurnV1, StdbMatchV1,
    rows::{stdb_match_membership_v1__view, stdb_match_participant_v1__view, stdb_match_turn_v1__view, stdb_match_v1__view},
};
use spacetimedb::{AnonymousViewContext, ViewContext};

pub(crate) fn my_match(ctx: &ViewContext) -> Option<StdbMatchV1> {
    let membership = ctx.db.stdb_match_membership_v1().player().find(ctx.sender())?;
    ctx.db.stdb_match_v1().match_id().find(membership.match_id)
}

pub(crate) fn my_participants(ctx: &ViewContext) -> Vec<StdbMatchParticipantV1> {
    let Some(membership) = ctx.db.stdb_match_membership_v1().player().find(ctx.sender()) else {
        return Vec::new();
    };
    ctx.db
        .stdb_match_participant_v1()
        .match_id()
        .filter(membership.match_id)
        .collect()
}

pub(crate) fn my_turn(ctx: &ViewContext) -> Option<StdbMatchTurnV1> {
    let membership = ctx.db.stdb_match_membership_v1().player().find(ctx.sender())?;
    ctx.db.stdb_match_turn_v1().match_id().find(membership.match_id)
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
