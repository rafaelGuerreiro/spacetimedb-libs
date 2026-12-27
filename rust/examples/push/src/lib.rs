//! FCM push example. The calling identity can manage its own registrations and request a test notification to itself.
#![expect(missing_docs, reason = "reducer macros generate undocumented items")]

use spacetimedb::{Identity, ProcedureContext, ReducerContext, Uuid, procedure, reducer};
use stdb_error::DbResult;
use stdb_push::{PushExt, PushGeneration};

/// Issues the installation and returns the generation the authenticated verifier records in the pending possession challenge.
#[procedure(name = "issue_push_installation")]
pub fn issue_push_installation(
    ctx: &mut ProcedureContext,
    owner: Identity,
    installation: Uuid,
) -> Result<PushGeneration, String> {
    ctx.try_with_tx(|tx| tx.issue_push_installation(owner, installation))
        .map_err(|error| error.to_string())
}

/// Commits a verified binding against the generation captured before the challenge was issued.
#[reducer(name = "register_verified_push")]
pub fn register_verified_push(
    ctx: &ReducerContext,
    owner: Identity,
    installation: Uuid,
    expected_generation: PushGeneration,
    token: String,
) -> DbResult<()> {
    ctx.register_verified_push_device(owner, installation, expected_generation, token)
}

/// Invalidates the caller's pending proofs and removes any active registration when push is disabled.
#[reducer(name = "unregister_push")]
pub fn unregister_push(ctx: &ReducerContext, installation: Uuid) {
    ctx.unregister_push_device(installation)
}

/// Queues a fixed notification to the caller. Enable this reducer only in private QA deployments.
#[reducer(name = "test_my_push")]
pub fn test_my_push(ctx: &ReducerContext) -> DbResult<()> {
    ctx.queue_push(ctx.sender(), "Push test", "Your installation is registered.")?;
    Ok(())
}
