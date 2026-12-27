//! An opt-in scheduled drain for one Firebase app stream.

#![expect(
    missing_docs,
    unused_qualifications,
    reason = "the SpacetimeDB macros generate undocumented items and fully qualified paths"
)]

use spacetimedb::{Identity, ProcedureContext, ReducerContext, ScheduleAt, Table, env, procedure, reducer, table};
use std::time::Duration;
use stdb_error::{DbError, DbResult, ResultExt};
use stdb_firebase_analytics::{
    FirebaseTelemetryMapping, configure_firebase_mapping, drain_firebase_events, set_firebase_consent,
};
use stdb_telemetry::{TelemetryExt, TelemetryValue};
use stdb_validate::ValidateExt;

#[env]
pub struct Env {
    pub TELEMETRY_OPERATOR_ID: Option<String>,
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

#[reducer(name = "complete_tutorial_step")]
pub fn complete_tutorial_step(ctx: &ReducerContext, step: u8) -> DbResult<()> {
    ctx.validate().number().name("step").range(1..=8).validate(step)?;
    ctx.telemetry_service("tutorial.step", TelemetryValue::Integer(i64::from(step)))?;
    Ok(())
}

#[reducer(name = "configure_analytics_mapping")]
pub fn configure_analytics_mapping(
    ctx: &ReducerContext,
    metric: String,
    mapping: Option<FirebaseTelemetryMapping>,
) -> DbResult<()> {
    require_operator(ctx)?;
    configure_firebase_mapping(ctx, &metric, mapping)
}

#[reducer(name = "configure_analytics_consent")]
pub fn configure_analytics_consent(
    ctx: &ReducerContext,
    identity: Identity,
    verified_app_instance: Option<String>,
) -> DbResult<()> {
    require_operator(ctx)?;
    set_firebase_consent(ctx, identity, verified_app_instance.as_deref())
}

fn require_operator(ctx: &ReducerContext) -> DbResult<()> {
    let configured = ctx.env.TELEMETRY_OPERATOR_ID();
    if configured.as_deref() == Some(ctx.sender().to_hex().as_str()) {
        Ok(())
    } else {
        Err(DbError::Forbidden("telemetry operator access required".into()))
    }
}
