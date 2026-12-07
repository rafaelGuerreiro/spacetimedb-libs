use crate::DeferredSignal;
use spacetimedb::{ReducerContext, Table, sats::bsatn};
use std::time::Duration;
use stdb_error::{DbResult, ResultExt};

#[expect(
    unused_qualifications,
    missing_docs,
    reason = "the table and reducer macros generate undocumented items with fully qualified paths that the lints blame on the attribute"
)]
mod table {
    use crate::{Dispatch, dispatch};
    use spacetimedb::{Identity, ReducerContext, ScheduleAt, Timestamp, reducer, table};
    use stdb_error::DbResult;
    use stdb_validate::ValidateExt;

    /// One pending deferred signal. The scheduler deletes the row when it runs.
    #[table(
        accessor = stdb_deferred_signal_v1,
        name = "stdb_deferred_signal_v1",
        private,
        cache_policy = required_on_disk,
        scheduled(stdb_deferred_signal_run_v1)
    )]
    #[derive(Debug)]
    pub struct StdbDeferredSignalV1 {
        /// Id of the job row.
        #[primary_key]
        #[auto_inc]
        pub job_id: u64,
        /// When the job runs.
        pub scheduled_at: ScheduleAt,
        /// `DeferredSignal::NAME` of the payload type.
        pub name: String,
        /// BSATN-encoded signal.
        pub payload: Vec<u8>,
        /// Who emitted it. In the scheduled reducer, `ctx.sender()` is the module itself.
        pub sender: Identity,
        /// When the signal was deferred.
        pub created_at: Timestamp,
    }

    /// Runs one deferred signal through the route.
    #[reducer(name = "stdb_deferred_signal_run_v1")]
    pub fn stdb_deferred_signal_run_v1(ctx: &ReducerContext, job: StdbDeferredSignalV1) -> DbResult<()> {
        ctx.require_internal_access()?;
        dispatch::route(ctx, &Dispatch::Deferred(&job))
    }
}

pub use table::{StdbDeferredSignalV1, stdb_deferred_signal_run_v1, stdb_deferred_signal_v1};

pub(crate) fn enqueue<S: DeferredSignal>(ctx: &ReducerContext, signal: &S, delay: Duration) -> DbResult<()> {
    let payload = bsatn::to_vec(signal).map_internal_ctx(format!("failed to encode deferred signal '{}'", S::NAME))?;

    let job = ctx
        .db
        .stdb_deferred_signal_v1()
        .try_insert(StdbDeferredSignalV1 {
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
