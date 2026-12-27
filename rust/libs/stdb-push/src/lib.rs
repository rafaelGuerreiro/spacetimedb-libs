//! Server-side mobile notifications through Firebase Cloud Messaging HTTP v1.
#![expect(
    missing_docs,
    unused_qualifications,
    reason = "SpacetimeDB macros generate undocumented items and fully qualified paths"
)]

mod fcm;
mod outbox;

pub use outbox::{StdbPushDeliveryV1, StdbPushSweepV1, stdb_push_delivery_v1, stdb_push_sweep_run_v1, stdb_push_sweep_v1};

use spacetimedb::{Identity, ReducerContext, Table, Timestamp, Uuid, env, table};
use stdb_error::{DbError, DbResult};
use stdb_validate::{ValidateExt, ValidationError};

const MAX_DEVICES: usize = 16;

/// Publish-time FCM configuration. The helper credential is never stored in a table.
#[env]
pub struct PushEnv {
    pub STDB_PUSH_PROJECT_ID: Option<String>,
    pub STDB_PUSH_REGISTRATION_VERIFIER: Option<String>,
    pub STDB_PUSH_TOKEN_HELPER_URL: Option<String>,
    pub STDB_PUSH_TOKEN_HELPER_SECRET: Option<String>,
}

/// A single installation's current FCM registration. Each committed binding gets a new id.
#[table(accessor = stdb_push_device_v1, name = "stdb_push_device_v1", private, cache_policy = required_on_disk)]
pub struct StdbPushDeviceV1 {
    #[primary_key]
    #[auto_inc]
    pub registration_id: u64,
    #[index(btree)]
    pub owner: Identity,
    pub installation: Uuid,
    #[index(btree)]
    pub token: String,
    pub refreshed_at: Timestamp,
}

/// Retains write ordering for an owner and installation after its active registration is removed.
#[table(accessor = stdb_push_generation_v1, name = "stdb_push_generation_v1", private, cache_policy = required_on_disk)]
pub struct StdbPushGenerationV1 {
    /// The owner identity and installation UUID, separated by a colon.
    #[primary_key]
    pub installation_key: String,
    pub generation: u64,
}

/// Manage verified device bindings and queue deliveries from authorized server code.
pub trait PushExt {
    /// Reads the generation the configured verifier must capture when authorizing a claim.
    /// An installation with no previous writes has generation zero.
    fn verified_push_generation(&self, owner: Identity, installation: Uuid) -> DbResult<u64>;

    /// Commits an exact binding approved by the configured verifier at `expected_generation`.
    /// The verifier authenticates the owner and verifies token possession by the installation.
    /// A stale generation returns a conflict. Propagate any error to roll back the transaction.
    fn register_verified_push_device(
        &self,
        owner: Identity,
        installation: Uuid,
        expected_generation: u64,
        token: String,
    ) -> DbResult<()>;

    /// Advances the caller's installation generation and removes its active registration, if any.
    fn unregister_push_device(&self, installation: Uuid) -> DbResult<()>;

    /// Queues a notification to the recipient's currently registered installations and returns the device count.
    /// Call only after applying the application's send authorization and rate limits.
    fn queue_push(&self, recipient: Identity, title: &str, body: &str) -> DbResult<usize>;
}

impl PushExt for ReducerContext {
    fn verified_push_generation(&self, owner: Identity, installation: Uuid) -> DbResult<u64> {
        require_verifier(self.sender(), self.env.STDB_PUSH_REGISTRATION_VERIFIER().as_deref())?;
        Ok(load_generation(self, owner, installation).generation)
    }

    fn register_verified_push_device(
        &self,
        owner: Identity,
        installation: Uuid,
        expected_generation: u64,
        token: String,
    ) -> DbResult<()> {
        require_verifier(self.sender(), self.env.STDB_PUSH_REGISTRATION_VERIFIER().as_deref())?;
        let mut fence = load_generation(self, owner, installation);
        fence.advance(Some(expected_generation))?;

        self.validate().string().name("token").range(1..=4096).validate(&token)?;
        if !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(ValidationError::field_invalid("token", "must contain only visible ASCII"));
        }

        let devices = self.db.stdb_push_device_v1();
        let current_id = devices
            .owner()
            .filter(owner)
            .find(|row| row.installation == installation)
            .map(|row| row.registration_id);
        if devices
            .token()
            .filter(&token)
            .any(|row| Some(row.registration_id) != current_id)
        {
            return Err(DbError::Conflict("FCM token is already registered".into()));
        }
        if current_id.is_none() && devices.owner().filter(owner).count() >= MAX_DEVICES {
            return Err(DbError::Conflict("push device limit reached".into()));
        }
        devices
            .try_insert(StdbPushDeviceV1 {
                registration_id: 0,
                owner,
                installation,
                token,
                refreshed_at: self.timestamp,
            })
            .map_err(|_| DbError::internal("failed to register push device"))?;
        if let Some(id) = current_id {
            devices.registration_id().delete(id);
        }
        save_generation(self, fence)
    }

    fn unregister_push_device(&self, installation: Uuid) -> DbResult<()> {
        let owner = self.sender();
        let mut fence = load_generation(self, owner, installation);
        fence.advance(None)?;
        save_generation(self, fence)?;

        let devices = self.db.stdb_push_device_v1();
        if let Some(row) = devices.owner().filter(owner).find(|row| row.installation == installation) {
            devices.registration_id().delete(row.registration_id);
        }
        Ok(())
    }

    fn queue_push(&self, recipient: Identity, title: &str, body: &str) -> DbResult<usize> {
        outbox::enqueue(self, recipient, title, body)
    }
}

fn load_generation(ctx: &ReducerContext, owner: Identity, installation: Uuid) -> StdbPushGenerationV1 {
    let installation_key = format!("{}:{installation}", owner.to_hex());
    ctx.db
        .stdb_push_generation_v1()
        .installation_key()
        .find(&installation_key)
        .unwrap_or(StdbPushGenerationV1 {
            installation_key,
            generation: 0,
        })
}

fn save_generation(ctx: &ReducerContext, fence: StdbPushGenerationV1) -> DbResult<()> {
    let generations = ctx.db.stdb_push_generation_v1();
    if fence.generation == 1 {
        generations
            .try_insert(fence)
            .map_err(|_| DbError::internal("failed to store push generation"))?;
    } else {
        generations.installation_key().update(fence);
    }
    Ok(())
}

impl StdbPushGenerationV1 {
    fn advance(&mut self, expected: Option<u64>) -> DbResult<()> {
        if expected.is_some_and(|expected| expected != self.generation) {
            return Err(DbError::Conflict("push installation generation changed".into()));
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| DbError::internal("push installation generation exhausted"))?;
        Ok(())
    }
}

fn require_verifier(sender: Identity, configured: Option<&str>) -> DbResult<()> {
    if configured != Some(sender.to_hex().as_str()) {
        return Err(DbError::Forbidden(
            "verified push registration requires the configured backend identity".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn initial_fence() -> StdbPushGenerationV1 {
        StdbPushGenerationV1 {
            installation_key: "owner:installation".into(),
            generation: 0,
        }
    }

    #[test]
    fn stale_rotation_cannot_overwrite_a_newer_binding() {
        let mut fence = initial_fence();
        fence.advance(Some(0)).unwrap();
        let delayed_rotation = fence.generation;
        fence.advance(Some(delayed_rotation)).unwrap();
        assert!(matches!(fence.advance(Some(delayed_rotation)), Err(DbError::Conflict(_))));
        assert_eq!(fence.generation, 2);
    }

    #[test]
    fn logout_fences_pending_registration_even_without_an_active_binding() {
        for initial_generation in [0, 1] {
            let mut fence = initial_fence();
            fence.generation = initial_generation;
            fence.advance(None).unwrap();
            assert!(matches!(fence.advance(Some(initial_generation)), Err(DbError::Conflict(_))));
            assert_eq!(fence.generation, initial_generation + 1);
        }
    }

    #[test]
    fn duplicate_completion_does_not_advance_generation() {
        let mut fence = initial_fence();
        fence.advance(Some(0)).unwrap();
        assert!(matches!(fence.advance(Some(0)), Err(DbError::Conflict(_))));
        assert_eq!(fence.generation, 1);
        fence.advance(Some(1)).unwrap();
        assert!(matches!(fence.advance(Some(0)), Err(DbError::Conflict(_))));
        assert_eq!(fence.generation, 2);
    }

    #[test]
    fn only_configured_verifier_can_attest_for_an_installation() {
        let verifier = Identity::from_byte_array([7; 32]);
        let client = Identity::from_byte_array([9; 32]);
        assert!(require_verifier(verifier, Some(verifier.to_hex().as_str())).is_ok());
        assert!(require_verifier(client, Some(verifier.to_hex().as_str())).is_err());
        assert!(require_verifier(verifier, Some("invalid")).is_err());
        assert!(require_verifier(verifier, None).is_err());
    }
}
