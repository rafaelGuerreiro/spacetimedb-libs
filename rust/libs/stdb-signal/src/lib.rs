//! In-module signal bus for SpacetimeDB.
//!
//! Any crate (the app or a plugin) defines its own signal types and emits them with
//! [`SignalExt`]. The app wires every handler in one route function and marks it once with
//! [`macro@route`]. A missing route is a link error, not a runtime surprise.
//!
//! - [`SignalExt::emit`] runs the route inside the current transaction. A handler error is
//!   returned, so `?` rolls the reducer back.
//! - [`SignalExt::emit_and_forget`] runs the route and logs a handler error instead.
//! - [`SignalExt::defer`] stores a [`DeferredSignal`] in a scheduled table. The route sees it
//!   in a separate transaction after the current one commits. If the current transaction rolls
//!   back, the deferred signal is dropped with it.
//!
//! This is not SpacetimeDB's event tables: those send rows to clients and have no server-side
//! handler. A route can still insert into an event table to tell clients that something happened.

mod deferred;
mod dispatch;

pub use deferred::{StdbDeferredSignalV1, stdb_deferred_signal_run_v1, stdb_deferred_signal_v1};
#[cfg(not(target_arch = "wasm32"))]
pub use dispatch::set_native_route;
pub use dispatch::{Dispatch, Route};

use spacetimedb::{DeserializeOwned, ReducerContext, Serialize};
use std::{any::Any, fmt::Debug, time::Duration};
use stdb_error::DbResult;

/// A value that can be emitted to the route. Implement it on your own enums or structs.
pub trait Signal: Any + Debug {}

/// A signal that can be stored and handled later, in its own transaction.
///
/// Deferred rows outlive module republishes, so `NAME` must stay stable across versions.
/// Put a version in it, e.g. `"inventory.cleanup.v1"`.
pub trait DeferredSignal: Serialize + DeserializeOwned + Debug {
    /// Stable name stored with the deferred row.
    const NAME: &'static str;
}

/// Emits signals from a reducer context.
pub trait SignalExt {
    /// Runs the route now. A handler error is returned to the caller.
    fn emit<S: Signal>(&self, signal: S) -> DbResult<()>;

    /// Runs the route now. A handler error is logged and not returned.
    fn emit_and_forget<S: Signal>(&self, signal: S);

    /// Runs the route in a new transaction, right after the current one commits.
    fn defer<S: DeferredSignal>(&self, signal: S) -> DbResult<()> {
        self.defer_in(signal, Duration::ZERO)
    }

    /// Runs the route in a new transaction, `delay` after the current one.
    fn defer_in<S: DeferredSignal>(&self, signal: S, delay: Duration) -> DbResult<()>;
}

impl SignalExt for ReducerContext {
    fn emit<S: Signal>(&self, signal: S) -> DbResult<()> {
        dispatch::route(self, &Dispatch::Emitted(&signal))
    }

    fn emit_and_forget<S: Signal>(&self, signal: S) {
        if let Err(err) = dispatch::route(self, &Dispatch::Emitted(&signal)) {
            log::warn!(
                "signal handler failed: sender={}, signal={signal:?}, error={err}",
                self.sender()
            );
        }
    }

    fn defer_in<S: DeferredSignal>(&self, signal: S, delay: Duration) -> DbResult<()> {
        deferred::enqueue(self, &signal, delay)
    }
}

/// Registers the function below it as the app's route. Put it on exactly one function, in the crate that builds the
/// module, the way `#[reducer]` marks a reducer.
///
/// The function must have the shape of [`Route`]: `fn(&ReducerContext, &Dispatch<'_>) -> DbResult<()>`. It cannot be
/// `async`, generic or a method. No route is a link error, not a runtime surprise.
///
/// The expansion names `::stdb_signal`, so depend on the crate under its own name.
///
/// Two routes in one module are rejected when compiling for wasm (they define the same dispatch symbol), while native
/// builds accept both and only use the one registered with [`set_native_route`].
///
/// ```
/// use spacetimedb::ReducerContext;
/// use stdb_error::DbResult;
/// use stdb_signal::Dispatch;
///
/// #[stdb_signal::route]
/// fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
///     let _ = (ctx, dispatch);
///     Ok(())
/// }
/// ```
///
/// A wrong signature is a compile error on the offending part:
///
/// ```compile_fail
/// use spacetimedb::ReducerContext;
/// use stdb_error::DbResult;
///
/// #[stdb_signal::route]
/// fn route(ctx: &ReducerContext) -> DbResult<()> {
///     Ok(())
/// }
/// ```
///
/// Native builds (`cargo test`) have no module linker, so tests call [`set_native_route`] with the function.
#[doc(inline)]
pub use stdb_macros::route;

#[doc(hidden)]
pub mod __private {
    pub use spacetimedb::ReducerContext;
    pub use stdb_error::DbResult;
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use stdb_error::DbError;

    #[derive(Debug)]
    struct Fails;
    impl Signal for Fails {}

    #[derive(Debug)]
    struct Passes;
    impl Signal for Passes {}

    fn route(_ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
        if dispatch.emitted::<Fails>().is_some() {
            return Err(DbError::internal("handler failed"));
        }
        Ok(())
    }

    #[test]
    fn emit_returns_the_handler_error() {
        set_native_route(Some(route));
        let ctx = ReducerContext::__dummy();

        assert_eq!(ctx.emit(Fails).unwrap_err().to_string(), "E500: handler failed");
        assert!(ctx.emit(Passes).is_ok());
    }

    #[test]
    fn emit_and_forget_does_not_return_the_handler_error() {
        set_native_route(Some(route));
        let ctx = ReducerContext::__dummy();

        // Returns `()`: nothing to propagate. The test is that it does not panic.
        ctx.emit_and_forget(Fails);
    }

    #[test]
    fn emit_without_a_route_is_an_error() {
        set_native_route(None);
        let ctx = ReducerContext::__dummy();

        let err = ctx.emit(Passes).unwrap_err().to_string();
        assert!(err.contains("no signal route"), "unexpected error: {err}");
    }
}
