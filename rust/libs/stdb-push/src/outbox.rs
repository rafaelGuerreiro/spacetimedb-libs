use crate::{fcm, stdb_push_device_v1};
use spacetimedb::{Identity, ProcedureContext, ReducerContext, ScheduleAt, Table, Timestamp, procedure, table};
use std::time::Duration;
use stdb_error::{DbError, DbResult, ResultExt};
use stdb_validate::ValidateExt;

const MAX_ATTEMPTS: u8 = 3;
const MAX_AGE: Duration = Duration::from_secs(3600);
const LEASE_DURATION: Duration = Duration::from_secs(45);
const SWEEP_INTERVAL: Duration = Duration::from_secs(5);
const SWEEP_ID: u64 = 1;
const SWEEP_BATCH: usize = 4;

/// Pending work survives scheduler restarts and is deleted only on terminal settlement or expiry.
#[table(accessor = stdb_push_delivery_v1, name = "stdb_push_delivery_v1", private, cache_policy = required_on_disk)]
pub struct StdbPushDeliveryV1 {
    #[primary_key]
    #[auto_inc]
    pub delivery_id: u64,
    pub registration_id: u64,
    pub title: String,
    pub body: String,
    pub attempts: u8,
    pub expires_at: Timestamp,
    #[index(btree)]
    pub available_at: Timestamp,
    pub leased: bool,
}

/// One recurring wakeup for the entire outbox.
#[table(
    accessor = stdb_push_sweep_v1,
    name = "stdb_push_sweep_v1",
    private,
    cache_policy = required_on_disk,
    scheduled(stdb_push_sweep_run_v1)
)]
pub struct StdbPushSweepV1 {
    #[primary_key]
    pub sweep_id: u64,
    pub scheduled_at: ScheduleAt,
}

pub(crate) fn enqueue(ctx: &ReducerContext, recipient: Identity, title: &str, body: &str) -> DbResult<usize> {
    fcm::validate_notification(title, body)?;
    let mut count = 0;
    for device in ctx.db.stdb_push_device_v1().owner().filter(recipient) {
        ctx.db
            .stdb_push_delivery_v1()
            .try_insert(StdbPushDeliveryV1 {
                delivery_id: 0,
                registration_id: device.registration_id,
                title: title.into(),
                body: body.into(),
                attempts: 0,
                expires_at: ctx.timestamp + MAX_AGE,
                available_at: ctx.timestamp,
                leased: false,
            })
            .map_err(|_| DbError::internal("failed to queue push delivery"))?;
        count += 1;
    }
    let sweep = ctx.db.stdb_push_sweep_v1();
    if count > 0 && sweep.sweep_id().find(SWEEP_ID).is_none() {
        sweep
            .try_insert(StdbPushSweepV1 {
                sweep_id: SWEEP_ID,
                scheduled_at: ScheduleAt::Interval(SWEEP_INTERVAL.into()),
            })
            .map_internal_ctx("failed to schedule push outbox sweep")?;
    }
    Ok(count)
}

/// Reclaims pending and expired-lease rows in bounded batches.
#[procedure(name = "stdb_push_sweep_run_v1")]
pub fn stdb_push_sweep_run_v1(ctx: &mut ProcedureContext, _sweep: StdbPushSweepV1) {
    if sweep(ctx).is_err() {
        log::warn!("push outbox sweep did not complete");
    }
}

fn sweep(ctx: &mut ProcedureContext) -> DbResult<()> {
    ctx.require_internal_access()?;
    for _ in 0..SWEEP_BATCH {
        match ctx.with_tx(|tx| claim(tx)) {
            Claim::Empty => break,
            Claim::Discarded => {},
            Claim::Delivery { job, token } => {
                let outcome = fcm::send(ctx, &token, &job.title, &job.body);
                ctx.with_tx(|tx| settle(tx, &job, &outcome));
            },
        }
    }
    Ok(())
}

enum Claim {
    Empty,
    Discarded,
    Delivery { job: StdbPushDeliveryV1, token: String },
}

fn claim(ctx: &ReducerContext) -> Claim {
    let outbox = ctx.db.stdb_push_delivery_v1();
    let Some(mut job) = outbox.available_at().filter(..=ctx.timestamp).next() else {
        return Claim::Empty;
    };
    let device = ctx.db.stdb_push_device_v1().registration_id().find(job.registration_id);
    let (true, Some(device)) = (job.claim_at(ctx.timestamp), device) else {
        outbox.delivery_id().delete(job.delivery_id);
        return Claim::Discarded;
    };
    Claim::Delivery {
        job: outbox.delivery_id().update(job),
        token: device.token,
    }
}

fn settle(ctx: &ReducerContext, claimed: &StdbPushDeliveryV1, outcome: &fcm::Outcome) {
    let outbox = ctx.db.stdb_push_delivery_v1();
    let Some(mut current) = outbox.delivery_id().find(claimed.delivery_id) else {
        return;
    };
    if !current.can_settle(claimed.attempts, ctx.timestamp) {
        return;
    }

    match outcome {
        fcm::Outcome::Sent => {},
        fcm::Outcome::InvalidToken => {
            ctx.db.stdb_push_device_v1().registration_id().delete(current.registration_id);
        },
        fcm::Outcome::Retry(minimum) => {
            if current.retry_at(ctx.timestamp, *minimum) {
                outbox.delivery_id().update(current);
                return;
            }
            log::warn!("push delivery {} exhausted its retry budget", current.delivery_id);
        },
        fcm::Outcome::Rejected(reason) => {
            log::warn!("push delivery {} rejected ({reason})", current.delivery_id);
        },
    }
    outbox.delivery_id().delete(current.delivery_id);
}

impl StdbPushDeliveryV1 {
    fn claim_at(&mut self, now: Timestamp) -> bool {
        if self.available_at > now || self.expires_at <= now || self.attempts >= MAX_ATTEMPTS {
            return false;
        }
        self.attempts += 1;
        self.leased = true;
        self.available_at = (now + LEASE_DURATION).min(self.expires_at);
        true
    }

    fn can_settle(&self, attempt: u8, now: Timestamp) -> bool {
        self.leased && self.attempts == attempt && now < self.available_at
    }

    fn retry_at(&mut self, now: Timestamp, minimum: Duration) -> bool {
        let delay = Duration::from_secs(60 * u64::from(self.attempts)).max(minimum);
        if self.attempts >= MAX_ATTEMPTS || delay >= MAX_AGE || now + delay >= self.expires_at {
            return false;
        }
        self.available_at = now + delay;
        self.leased = false;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(now: Timestamp) -> StdbPushDeliveryV1 {
        StdbPushDeliveryV1 {
            delivery_id: 1,
            registration_id: 2,
            title: "Hello".into(),
            body: "World".into(),
            attempts: 0,
            expires_at: now + MAX_AGE,
            available_at: now,
            leased: false,
        }
    }

    #[test]
    fn scheduler_interruption_before_claim_leaves_pending_delivery_discoverable() {
        let mut job = job(Timestamp::UNIX_EPOCH);
        let next_sweep = Timestamp::UNIX_EPOCH + SWEEP_INTERVAL;
        assert!(job.claim_at(next_sweep));
        assert_eq!(job.attempts, 1);
    }

    #[test]
    fn expired_lease_is_reclaimed_and_stale_settlement_is_fenced() {
        let now = Timestamp::UNIX_EPOCH;
        let mut job = job(now);
        assert!(job.claim_at(now));
        assert!(!job.claim_at(now + SWEEP_INTERVAL));
        let lease_expiry = now + LEASE_DURATION;
        assert!(!job.can_settle(1, lease_expiry));
        assert!(job.claim_at(lease_expiry));
        assert!(!job.can_settle(1, lease_expiry));
        assert!(job.can_settle(2, lease_expiry));
        assert!(job.claim_at(lease_expiry + LEASE_DURATION));
        assert!(!job.claim_at(lease_expiry + LEASE_DURATION + LEASE_DURATION));
    }

    #[test]
    fn retry_honors_minimum_delay_and_clears_the_lease() {
        let now = Timestamp::UNIX_EPOCH;
        let mut job = job(now);
        assert!(job.claim_at(now));
        let retry_delay = Duration::from_secs(300);
        assert!(job.retry_at(now, retry_delay));
        assert!(!job.can_settle(1, now));
        assert!(!job.claim_at(now + LEASE_DURATION));
        assert!(job.claim_at(now + retry_delay));
        assert!(!job.retry_at(now + retry_delay, MAX_AGE));
        assert!(!job.claim_at(now + MAX_AGE));
    }
}
