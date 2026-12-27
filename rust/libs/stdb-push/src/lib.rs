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

/// A single installation's current FCM registration. Its id changes when its token changes.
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

/// Manage the caller's device registrations, and queue deliveries from authorized server code.
pub trait PushExt {
    /// Records a binding verified by the trusted backend identified by `STDB_PUSH_REGISTRATION_VERIFIER`.
    /// The backend authenticates `owner` and verifies possession of the FCM token by `installation`
    /// before attesting to this exact tuple.
    fn register_verified_push_device(&self, owner: Identity, installation: Uuid, token: String) -> DbResult<()>;

    /// Removes the caller's current registration for this installation.
    fn unregister_push_device(&self, installation: Uuid);

    /// Queues a notification to the recipient's currently registered installations and returns the device count.
    /// Call only after applying the application's send authorization and rate limits.
    fn queue_push(&self, recipient: Identity, title: &str, body: &str) -> DbResult<usize>;
}

impl PushExt for ReducerContext {
    fn register_verified_push_device(&self, owner: Identity, installation: Uuid, token: String) -> DbResult<()> {
        require_verifier(self.sender(), self.env.STDB_PUSH_REGISTRATION_VERIFIER().as_deref())?;
        self.validate().string().name("token").range(1..=4096).validate(&token)?;
        if !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(ValidationError::field_invalid("token", "must contain only visible ASCII"));
        }

        let devices = self.db.stdb_push_device_v1();
        let current = match devices.owner().filter(owner).find(|row| row.installation == installation) {
            Some(mut row) if row.token == token => {
                row.refreshed_at = self.timestamp;
                devices.registration_id().update(row);
                return Ok(());
            },
            current => current,
        };
        if devices.token().filter(&token).next().is_some() {
            return Err(DbError::Conflict("FCM token is already registered".into()));
        }
        if let Some(row) = current {
            devices.registration_id().delete(row.registration_id);
        } else if devices.owner().filter(owner).count() >= MAX_DEVICES {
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
        Ok(())
    }

    fn unregister_push_device(&self, installation: Uuid) {
        let devices = self.db.stdb_push_device_v1();
        if let Some(row) = devices
            .owner()
            .filter(self.sender())
            .find(|row| row.installation == installation)
        {
            devices.registration_id().delete(row.registration_id);
        }
    }

    fn queue_push(&self, recipient: Identity, title: &str, body: &str) -> DbResult<usize> {
        outbox::enqueue(self, recipient, title, body)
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
