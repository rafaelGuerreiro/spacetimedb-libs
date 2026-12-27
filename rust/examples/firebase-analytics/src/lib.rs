//! An opt-in scheduled drain for one Firebase app stream.

#![expect(
    missing_docs,
    unused_qualifications,
    reason = "the SpacetimeDB macros generate undocumented items and fully qualified paths"
)]

use spacetimedb::{ProcedureContext, ReducerContext, ScheduleAt, Table, env, procedure, reducer, table};
use std::time::Duration;
use stdb_error::{DbResult, ResultExt};
use stdb_firebase_analytics::drain_firebase_events;
use stdb_validate::ValidateExt;

#[env]
pub struct Env {
    pub FIREBASE_ANALYTICS_APP_ID: Option<String>,
    pub FIREBASE_ANALYTICS_API_SECRET: Option<String>,
}

#[table(
    accessor = stdb_firebase_analytics_schedule_v1,
    name = "stdb_firebase_analytics_schedule_v1",
    private,
    cache_policy = required_on_disk,
    scheduled(stdb_firebase_analytics_drain_v1)
)]
pub struct StdbFirebaseAnalyticsScheduleV1 {
    #[primary_key]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
}

#[reducer(init, name = "init")]
pub fn init(ctx: &ReducerContext) -> DbResult<()> {
    ctx.db
        .stdb_firebase_analytics_schedule_v1()
        .try_insert(StdbFirebaseAnalyticsScheduleV1 {
            id: 1,
            scheduled_at: Duration::from_secs(10).into(),
        })
        .map_internal_ctx("failed to schedule the Firebase Analytics drain")?;
    Ok(())
}

#[procedure(name = "stdb_firebase_analytics_drain_v1")]
pub fn stdb_firebase_analytics_drain_v1(
    ctx: &mut ProcedureContext,
    _schedule: StdbFirebaseAnalyticsScheduleV1,
) -> Result<(), String> {
    ctx.require_internal_access().map_err(|error| error.to_string())?;
    let app_id = ctx.env.FIREBASE_ANALYTICS_APP_ID();
    let secret = ctx.env.FIREBASE_ANALYTICS_API_SECRET();
    drain_firebase_events(ctx, app_id.as_deref().zip(secret.as_deref())).map_err(|error| error.to_string())
}
