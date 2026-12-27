//! Server-side mobile notifications through Firebase Cloud Messaging HTTP v1.
#![expect(
    missing_docs,
    unused_qualifications,
    reason = "SpacetimeDB macros generate undocumented items and fully qualified paths"
)]

mod fcm;

use spacetimedb::{Identity, ProcedureContext, ReducerContext, ScheduleAt, Table, Timestamp, Uuid, env, procedure, table};
use std::time::Duration;
use stdb_error::{DbError, DbResult, ResultExt};
use stdb_validate::{ValidateExt, ValidationError};

const MAX_DEVICES: usize = 16;
const MAX_ATTEMPTS: u8 = 3;
const MAX_AGE: Duration = Duration::from_secs(3600);

/// Publish-time FCM configuration. The helper credential is never stored in a table.
#[env]
pub struct PushEnv {
    pub STDB_PUSH_PROJECT_ID: Option<String>,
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

/// A scheduled delivery to a particular registration version.
#[table(
    accessor = stdb_push_delivery_v1,
    name = "stdb_push_delivery_v1",
    private,
    cache_policy = required_on_disk,
    scheduled(stdb_push_deliver_v1)
)]
pub struct StdbPushDeliveryV1 {
    #[primary_key]
    #[auto_inc]
    pub delivery_id: u64,
    pub scheduled_at: ScheduleAt,
    pub registration_id: u64,
    pub title: String,
    pub body: String,
    pub attempt: u8,
    pub expires_at: Timestamp,
}

/// Manage the caller's device registrations, and queue deliveries from authorized server code.
pub trait PushExt {
    /// Registers or refreshes the caller's FCM token for a stable, app-generated installation UUID.
    fn register_push_device(&self, installation: Uuid, token: String) -> DbResult<()>;

    /// Removes the caller's current registration for this installation.
    fn unregister_push_device(&self, installation: Uuid);

    /// Queues a notification to the recipient's currently registered installations and returns the device count.
    /// Call only after applying the application's send authorization and rate limits.
    fn queue_push(&self, recipient: Identity, title: &str, body: &str) -> DbResult<usize>;
}

impl PushExt for ReducerContext {
    fn register_push_device(&self, installation: Uuid, token: String) -> DbResult<()> {
        self.validate().string().name("token").range(1..=4096).validate(&token)?;
        if !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(ValidationError::field_invalid("token", "must contain only visible ASCII"));
        }

        let devices = self.db.stdb_push_device_v1();
        let owner = self.sender();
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
        self.validate()
            .string()
            .name("title")
            .range(1..=200)
            .max_bytes(200)
            .validate(title)?;
        self.validate()
            .string()
            .name("body")
            .range(1..=500)
            .max_bytes(500)
            .validate(body)?;
        let mut count = 0;
        for row in self.db.stdb_push_device_v1().owner().filter(recipient) {
            schedule(
                self,
                StdbPushDeliveryV1 {
                    delivery_id: 0,
                    scheduled_at: self.timestamp.into(),
                    registration_id: row.registration_id,
                    title: title.into(),
                    body: body.into(),
                    attempt: 1,
                    expires_at: self.timestamp + MAX_AGE,
                },
            )?;
            count += 1;
        }
        Ok(count)
    }
}

fn schedule(ctx: &ReducerContext, job: StdbPushDeliveryV1) -> DbResult<u64> {
    ctx.db
        .stdb_push_delivery_v1()
        .try_insert(job)
        .map(|row| row.delivery_id)
        .map_internal_ctx("failed to schedule push delivery")
}

/// Sends one scheduled attempt. Only the module scheduler can invoke it.
#[procedure(name = "stdb_push_deliver_v1")]
pub fn stdb_push_deliver_v1(ctx: &mut ProcedureContext, job: StdbPushDeliveryV1) {
    if deliver(ctx, &job).is_err() {
        log::warn!("push delivery {} did not complete", job.delivery_id);
    }
}

fn deliver(ctx: &mut ProcedureContext, job: &StdbPushDeliveryV1) -> DbResult<()> {
    ctx.require_internal_access()?;
    let delay = Duration::from_secs(60 * u64::from(job.attempt));
    let Some((token, recovery_id)) = ctx.try_with_tx(|tx| -> DbResult<_> {
        let Some(device) = tx.db.stdb_push_device_v1().registration_id().find(job.registration_id) else {
            return Ok(None);
        };
        if tx.timestamp >= job.expires_at {
            return Ok(None);
        }
        // The host deletes a one-shot procedure row before calling it. Arm recovery before external I/O.
        let recovery_id = retry_at(tx, job, delay)?;
        Ok(Some((device.token, recovery_id)))
    })?
    else {
        return Ok(());
    };

    let result = fcm::send(ctx, &token, &job.title, &job.body);
    ctx.try_with_tx(|tx| -> DbResult<()> {
        let deliveries = tx.db.stdb_push_delivery_v1();
        match result {
            fcm::Outcome::Sent => {},
            fcm::Outcome::Unregistered => {
                tx.db.stdb_push_device_v1().registration_id().delete(job.registration_id);
            },
            fcm::Outcome::Retry(minimum) => {
                if recovery_id.is_some_and(|id| deliveries.delivery_id().delete(id))
                    && retry_at(tx, job, delay.max(minimum))?.is_some()
                {
                    return Ok(());
                }
                log::warn!("push delivery {} exhausted its retry budget", job.delivery_id);
                return Ok(());
            },
            fcm::Outcome::Rejected(status) => {
                log::warn!("push delivery {} rejected ({status})", job.delivery_id);
            },
        }
        if let Some(id) = recovery_id {
            deliveries.delivery_id().delete(id);
        }
        Ok(())
    })
}

fn retry_at(ctx: &ReducerContext, job: &StdbPushDeliveryV1, delay: Duration) -> DbResult<Option<u64>> {
    if job.attempt >= MAX_ATTEMPTS || delay >= MAX_AGE || ctx.timestamp + delay >= job.expires_at {
        return Ok(None);
    }
    schedule(
        ctx,
        StdbPushDeliveryV1 {
            delivery_id: 0,
            scheduled_at: (ctx.timestamp + delay).into(),
            registration_id: job.registration_id,
            title: job.title.clone(),
            body: job.body.clone(),
            attempt: job.attempt + 1,
            expires_at: job.expires_at,
        },
    )
    .map(Some)
}
