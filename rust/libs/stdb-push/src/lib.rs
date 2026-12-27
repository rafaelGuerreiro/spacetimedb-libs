//! Server-side mobile notifications through Firebase Cloud Messaging HTTP v1.
#![expect(
    missing_docs,
    unused_qualifications,
    reason = "SpacetimeDB macros generate undocumented items and fully qualified paths"
)]

mod fcm;
mod outbox;

pub use outbox::{StdbPushDeliveryV1, StdbPushSweepV1, stdb_push_delivery_v1, stdb_push_sweep_run_v1, stdb_push_sweep_v1};

use spacetimedb::{Identity, ReducerContext, SpacetimeType, Table, Timestamp, Uuid, env, table};
use stdb_error::{DbError, DbResult};
use stdb_validate::{ValidateExt, ValidationError};

const MAX_DEVICES: usize = 16;
const MAX_ISSUED_INSTALLATIONS: usize = 32;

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

/// A verifier-issued installation and its current revision.
#[table(accessor = stdb_push_generation_v1, name = "stdb_push_generation_v1", private, cache_policy = required_on_disk)]
pub struct StdbPushGenerationV1 {
    #[primary_key]
    pub issuance_id: u64,
    #[index(btree)]
    pub owner: Identity,
    pub installation: Uuid,
    pub revision: u64,
}

/// One persistent high-water mark keeps retired issuance IDs from cycling back.
#[table(accessor = stdb_push_issuance_v1, name = "stdb_push_issuance_v1", private, cache_policy = required_on_disk)]
pub struct StdbPushIssuanceV1 {
    #[primary_key]
    pub key: u8,
    pub last_issued: u64,
}

/// The fence captured before a possession challenge is issued.
#[derive(Clone, Copy, Debug, PartialEq, Eq, SpacetimeType)]
pub struct PushGeneration {
    pub issuance_id: u64,
    pub revision: u64,
}

/// Manage verified device bindings and queue deliveries from authorized server code.
pub trait PushExt {
    /// Issues or reads an installation fence for the configured verifier before it sends a challenge.
    /// When full, the oldest issuance without an active binding is retired to make room.
    fn issue_push_installation(&self, owner: Identity, installation: Uuid) -> DbResult<PushGeneration>;

    /// Commits an exact binding approved by the configured verifier at `expected_generation`.
    /// The verifier authenticates the owner and verifies token possession by the installation.
    /// A stale generation returns a conflict. Propagate any error to roll back the transaction.
    fn register_verified_push_device(
        &self,
        owner: Identity,
        installation: Uuid,
        expected_generation: PushGeneration,
        token: String,
    ) -> DbResult<()>;

    /// Retires an issued installation owned by the caller and removes any active registration.
    fn unregister_push_device(&self, installation: Uuid);

    /// Queues a notification to the recipient's currently registered installations and returns the device count.
    /// Call only after applying the application's send authorization and rate limits.
    fn queue_push(&self, recipient: Identity, title: &str, body: &str) -> DbResult<usize>;
}

impl PushExt for ReducerContext {
    fn issue_push_installation(&self, owner: Identity, installation: Uuid) -> DbResult<PushGeneration> {
        require_verifier(self.sender(), self.env.STDB_PUSH_REGISTRATION_VERIFIER().as_deref())?;
        let generations = self.db.stdb_push_generation_v1();
        let issued: Vec<_> = generations.owner().filter(owner).collect();
        if let Some(existing) = issued.iter().find(|row| row.installation == installation) {
            return Ok(existing.generation());
        }

        let retired = issuance_to_retire(&issued, |installation| {
            self.db
                .stdb_push_device_v1()
                .owner()
                .filter(owner)
                .any(|row| row.installation == installation)
        })?;
        let issuance_id = allocate_issuance(self)?;
        let fence = generations
            .try_insert(StdbPushGenerationV1 {
                issuance_id,
                owner,
                installation,
                revision: 0,
            })
            .map_err(|_| DbError::internal("failed to issue push installation"))?;
        if let Some(id) = retired {
            generations.issuance_id().delete(id);
        }
        Ok(fence.generation())
    }

    fn register_verified_push_device(
        &self,
        owner: Identity,
        installation: Uuid,
        expected_generation: PushGeneration,
        token: String,
    ) -> DbResult<()> {
        require_verifier(self.sender(), self.env.STDB_PUSH_REGISTRATION_VERIFIER().as_deref())?;
        let mut fence = load_generation(self, owner, installation)
            .ok_or_else(|| DbError::Conflict("push installation is no longer issued".into()))?;
        fence.advance(expected_generation)?;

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
        self.db.stdb_push_generation_v1().issuance_id().update(fence);
        Ok(())
    }

    fn unregister_push_device(&self, installation: Uuid) {
        let owner = self.sender();
        let Some(fence) = load_generation(self, owner, installation) else {
            return;
        };
        self.db.stdb_push_generation_v1().issuance_id().delete(fence.issuance_id);
        let devices = self.db.stdb_push_device_v1();
        if let Some(row) = devices.owner().filter(owner).find(|row| row.installation == installation) {
            devices.registration_id().delete(row.registration_id);
        }
    }

    fn queue_push(&self, recipient: Identity, title: &str, body: &str) -> DbResult<usize> {
        outbox::enqueue(self, recipient, title, body)
    }
}

fn allocate_issuance(ctx: &ReducerContext) -> DbResult<u64> {
    const KEY: u8 = 1;
    let counter = ctx.db.stdb_push_issuance_v1();
    if let Some(mut row) = counter.key().find(KEY) {
        row.last_issued = next_issuance(row.last_issued)?;
        let id = row.last_issued;
        counter.key().update(row);
        Ok(id)
    } else {
        counter
            .try_insert(StdbPushIssuanceV1 {
                key: KEY,
                last_issued: 1,
            })
            .map(|row| row.last_issued)
            .map_err(|_| DbError::internal("failed to initialize push issuance counter"))
    }
}

fn next_issuance(last_issued: u64) -> DbResult<u64> {
    last_issued
        .checked_add(1)
        .ok_or_else(|| DbError::internal("push issuance counter exhausted"))
}

fn load_generation(ctx: &ReducerContext, owner: Identity, installation: Uuid) -> Option<StdbPushGenerationV1> {
    find_issued(ctx.db.stdb_push_generation_v1().owner().filter(owner), installation)
}

fn find_issued(mut issued: impl Iterator<Item = StdbPushGenerationV1>, installation: Uuid) -> Option<StdbPushGenerationV1> {
    issued.find(|row| row.installation == installation)
}

fn issuance_to_retire(issued: &[StdbPushGenerationV1], mut is_bound: impl FnMut(Uuid) -> bool) -> DbResult<Option<u64>> {
    if issued.len() < MAX_ISSUED_INSTALLATIONS {
        return Ok(None);
    }
    issued
        .iter()
        .filter(|row| !is_bound(row.installation))
        .map(|row| row.issuance_id)
        .min()
        .map(Some)
        .ok_or_else(|| DbError::Conflict("push installation limit reached".into()))
}

impl StdbPushGenerationV1 {
    fn generation(&self) -> PushGeneration {
        PushGeneration {
            issuance_id: self.issuance_id,
            revision: self.revision,
        }
    }

    fn advance(&mut self, expected: PushGeneration) -> DbResult<()> {
        if expected != self.generation() {
            return Err(DbError::Conflict("push installation generation changed".into()));
        }
        self.revision = self
            .revision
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

    fn issued(id: u64) -> StdbPushGenerationV1 {
        StdbPushGenerationV1 {
            issuance_id: id,
            owner: Identity::from_byte_array([7; 32]),
            installation: Uuid::from_random_bytes_v4(u128::from(id).to_be_bytes()),
            revision: 0,
        }
    }

    #[test]
    fn stale_rotation_cannot_overwrite_a_newer_binding() {
        let mut fence = issued(1);
        fence.advance(fence.generation()).unwrap();
        let delayed = fence.generation();
        fence.advance(delayed).unwrap();
        assert!(matches!(fence.advance(delayed), Err(DbError::Conflict(_))));
        assert_eq!(fence.revision, 2);
    }

    #[test]
    fn unknown_logout_has_no_issuance_to_retire() {
        let known = issued(1);
        assert!(find_issued([known].into_iter(), issued(2).installation).is_none());
    }

    #[test]
    fn logout_before_first_binding_fences_delayed_proof_after_reissue() {
        let original = issued(1);
        let pending = original.generation();
        let installation = original.installation;
        assert_eq!(
            find_issued([original].into_iter(), installation).unwrap().issuance_id,
            pending.issuance_id
        );
        assert!(find_issued(std::iter::empty(), installation).is_none());
        let mut replacement = issued(2);
        replacement.installation = installation;
        assert!(matches!(replacement.advance(pending), Err(DbError::Conflict(_))));
        replacement.advance(replacement.generation()).unwrap();
    }

    #[test]
    fn issuance_cap_retires_oldest_unbound_slot_and_preserves_active_bindings() {
        let mut rows: Vec<_> = (1..MAX_ISSUED_INSTALLATIONS as u64).map(issued).collect();
        assert_eq!(issuance_to_retire(&rows, |_| false).unwrap(), None);
        rows.push(issued(MAX_ISSUED_INSTALLATIONS as u64));
        let bound = rows[0].installation;
        assert_eq!(
            issuance_to_retire(&rows, |installation| installation == bound).unwrap(),
            Some(2)
        );
    }

    #[test]
    fn issuance_counter_cannot_wrap_to_an_old_id() {
        assert_eq!(next_issuance(u64::MAX - 1).unwrap(), u64::MAX);
        assert!(next_issuance(u64::MAX).is_err());
    }

    #[test]
    fn duplicate_completion_does_not_advance_generation() {
        let mut fence = issued(1);
        let pending = fence.generation();
        fence.advance(pending).unwrap();
        assert!(matches!(fence.advance(pending), Err(DbError::Conflict(_))));
        assert_eq!(fence.revision, 1);
        fence.advance(fence.generation()).unwrap();
        assert!(matches!(fence.advance(pending), Err(DbError::Conflict(_))));
        assert_eq!(fence.revision, 2);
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
