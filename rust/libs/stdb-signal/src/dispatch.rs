use crate::{DeferredSignal, Signal, StdbDeferredSignalV1};
use spacetimedb::{ReducerContext, sats::bsatn};
use stdb_error::{DbResult, ResultExt};

/// The app's route: one function that receives every signal from every crate.
pub type Route = fn(&ReducerContext, &Dispatch<'_>) -> DbResult<()>;

/// What the route receives. Ask for the types you handle and ignore the rest.
#[derive(Debug)]
pub enum Dispatch<'a> {
    /// Emitted with `emit` / `emit_and_forget`, running in the emitter's transaction.
    Emitted(&'a dyn Signal),
    /// Emitted with `defer`, running in its own transaction.
    Deferred(&'a StdbDeferredSignalV1),
}

impl Dispatch<'_> {
    /// The emitted signal, if it is an `S`.
    pub fn emitted<S: Signal>(&self) -> Option<&S> {
        match self {
            Self::Emitted(signal) => (*signal as &dyn std::any::Any).downcast_ref::<S>(),
            Self::Deferred(_) => None,
        }
    }

    /// The deferred signal, if it is an `S`. Fails when the name matches but the payload doesn't
    /// decode, which means `S` changed without a new `NAME`.
    pub fn deferred<S: DeferredSignal>(&self) -> DbResult<Option<S>> {
        let Self::Deferred(job) = self else {
            return Ok(None);
        };
        if job.name != S::NAME {
            return Ok(None);
        }

        bsatn::from_slice::<S>(&job.payload).map(Some).map_internal_ctx(format!(
            "failed to decode deferred signal '{}' (job {})",
            S::NAME,
            job.job_id
        ))
    }
}

#[cfg(target_arch = "wasm32")]
#[expect(unsafe_code, reason = "links to the symbol that dispatcher! defines in the app crate")]
unsafe extern "Rust" {
    // Defined by `dispatcher!` in the app crate. The `_v1` suffix changes when this signature does.
    fn __stdb_signal_dispatch_v1(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()>;
}

#[cfg(target_arch = "wasm32")]
#[expect(unsafe_code, reason = "calls the symbol that dispatcher! defines in the app crate")]
pub(crate) fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
    // SAFETY: `dispatcher!` defines the symbol with this exact signature, using the types re-exported from
    // this crate, so both sides always agree. A missing definition fails at link time.
    unsafe { __stdb_signal_dispatch_v1(ctx, dispatch) }
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static NATIVE_ROUTE: std::cell::Cell<Option<Route>> = const { std::cell::Cell::new(None) };
}

/// Sets the route for native builds (`cargo test`), where `dispatcher!` has no effect.
#[cfg(not(target_arch = "wasm32"))]
pub fn set_native_route(route: Option<Route>) {
    NATIVE_ROUTE.with(|cell| cell.set(route));
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
    let Some(route) = NATIVE_ROUTE.with(|cell| cell.get()) else {
        return Err(stdb_error::DbError::internal(
            "no signal route set; call stdb_signal::set_native_route in native tests",
        ));
    };
    route(ctx, dispatch)
}

// The tests drive handlers through the native route, which doesn't exist on wasm.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use spacetimedb::{Identity, ScheduleAt, SpacetimeType, Timestamp};

    #[derive(Debug, PartialEq)]
    struct Ping(u32);
    impl Signal for Ping {}

    #[derive(Debug)]
    struct Pong;
    impl Signal for Pong {}

    #[derive(Debug, PartialEq, SpacetimeType)]
    struct Cleanup {
        target: u32,
    }
    impl DeferredSignal for Cleanup {
        const NAME: &'static str = "test.cleanup.v1";
    }

    fn job(name: &str, payload: Vec<u8>) -> StdbDeferredSignalV1 {
        StdbDeferredSignalV1 {
            job_id: 7,
            scheduled_at: ScheduleAt::Time(Timestamp::UNIX_EPOCH),
            name: name.to_string(),
            payload,
            sender: Identity::ZERO,
            created_at: Timestamp::UNIX_EPOCH,
        }
    }

    #[test]
    fn emitted_matches_only_its_own_type() {
        let ping = Ping(3);
        let dispatch = Dispatch::Emitted(&ping);

        assert_eq!(dispatch.emitted::<Ping>(), Some(&Ping(3)));
        assert!(dispatch.emitted::<Pong>().is_none());
        assert!(dispatch.deferred::<Cleanup>().unwrap().is_none());
    }

    #[test]
    fn deferred_decodes_when_the_name_matches() {
        let job = job(Cleanup::NAME, bsatn::to_vec(&Cleanup { target: 9 }).unwrap());
        let dispatch = Dispatch::Deferred(&job);

        assert_eq!(dispatch.deferred::<Cleanup>().unwrap(), Some(Cleanup { target: 9 }));
        assert!(dispatch.emitted::<Ping>().is_none());
    }

    #[test]
    fn deferred_ignores_other_names() {
        let job = job("other.v1", bsatn::to_vec(&Cleanup { target: 9 }).unwrap());

        assert!(Dispatch::Deferred(&job).deferred::<Cleanup>().unwrap().is_none());
    }

    #[test]
    fn deferred_fails_on_a_payload_that_does_not_decode() {
        let job = job(Cleanup::NAME, vec![1]);

        let err = Dispatch::Deferred(&job).deferred::<Cleanup>().unwrap_err().to_string();
        assert!(
            err.starts_with("E500: failed to decode deferred signal 'test.cleanup.v1' (job 7)"),
            "{err}"
        );
    }
}
