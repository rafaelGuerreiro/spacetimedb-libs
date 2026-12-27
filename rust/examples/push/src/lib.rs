//! FCM push example. The calling identity can manage its own registrations and request a test notification to itself.
#![expect(missing_docs, reason = "reducer macros generate undocumented items")]

use spacetimedb::{ReducerContext, Uuid, reducer};
use stdb_error::DbResult;
use stdb_push::PushExt;

/// Saves the FCM token for the caller's installation.
#[reducer(name = "register_push")]
pub fn register_push(ctx: &ReducerContext, installation: Uuid, token: String) -> DbResult<()> {
    ctx.register_push_device(installation, token)
}

/// Removes the caller's registration when the user disables push or signs out.
#[reducer(name = "unregister_push")]
pub fn unregister_push(ctx: &ReducerContext, installation: Uuid) {
    ctx.unregister_push_device(installation);
}

/// Queues a fixed notification to the caller. Enable this reducer only in private QA deployments.
#[reducer(name = "test_my_push")]
pub fn test_my_push(ctx: &ReducerContext) -> DbResult<()> {
    ctx.queue_push(ctx.sender(), "Push test", "Your installation is registered.")?;
    Ok(())
}
