use crate::{DeferredSignal, Dispatch, dispatch};
use spacetimedb::{Identity, ReducerContext, ScheduleAt, Table, Timestamp, reducer, sats::bsatn, table};
use std::time::Duration;
use stdb_error::{DbResult, ResultExt};
use stdb_validate::ValidateExt;

/// One pending deferred signal. The scheduler deletes the row when it runs.
#[table(
    accessor = stdb_priv_deferred_signal_v1,
    name = "stdb_priv_deferred_signal_v1",
    scheduled(stdb_priv_deferred_signal_run_v1)
)]
#[derive(Debug)]
pub struct StdbPrivDeferredSignalV1 {
    #[primary_key]
    #[auto_inc]
    pub job_id: u64,
    pub scheduled_at: ScheduleAt,
    /// `DeferredSignal::NAME` of the payload type.
    pub name: String,
    /// BSATN-encoded signal.
    pub payload: Vec<u8>,
    /// Who emitted it. In the scheduled reducer, `ctx.sender()` is the module itself.
    pub sender: Identity,
    pub created_at: Timestamp,
}

#[reducer(name = "stdb_priv_deferred_signal_run_v1")]
pub fn stdb_priv_deferred_signal_run_v1(ctx: &ReducerContext, job: StdbPrivDeferredSignalV1) -> DbResult<()> {
    ctx.require_internal_access()?;
    dispatch::route(ctx, &Dispatch::Deferred(&job))
}

pub(crate) fn enqueue<S: DeferredSignal>(ctx: &ReducerContext, signal: &S, delay: Duration) -> DbResult<()> {
    let payload = bsatn::to_vec(signal).map_internal_ctx(format!("failed to encode deferred signal '{}'", S::NAME))?;

    let job = ctx
        .db
        .stdb_priv_deferred_signal_v1()
        .try_insert(StdbPrivDeferredSignalV1 {
            job_id: 0,
            scheduled_at: (ctx.timestamp + delay).into(),
            name: S::NAME.to_string(),
            payload,
            sender: ctx.sender(),
            created_at: ctx.timestamp,
        })
        .map_internal_ctx(format!("failed to enqueue deferred signal '{}'", S::NAME))?;

    log::debug!(
        "deferred signal queued: job_id={}, name={}, sender={}",
        job.job_id,
        job.name,
        job.sender
    );
    Ok(())
}
