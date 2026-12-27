//! Queue Firebase app-stream events in a reducer and deliver them from a scheduled procedure.

use serde_json::{Map, Value, json};
use spacetimedb::{ProcedureContext, ReducerContext, Table, Timestamp};
use std::time::Duration;
use stdb_error::{DbError, DbResult};
use stdb_validate::{ValidateExt, ValidationError, validate};

mod telemetry;
mod transport;
pub use telemetry::{FirebasePropertyMapping, FirebaseTelemetryMapping, configure_firebase_mapping, set_firebase_consent};

const CAPACITY: u64 = 1024;
const DRAIN_LIMIT: usize = 4;
const EXPIRY_LIMIT: usize = 64;
const MAX_ATTEMPTS: u8 = 5;
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
// The host caps outbound HTTP at 180 seconds. Leave room for starting the call after the claim commits.
const LEASE: Duration = Duration::from_secs(185);

#[expect(unused_qualifications, reason = "the table macro generates fully qualified paths")]
mod table {
    use spacetimedb::{Timestamp, table};

    #[table(
        accessor = stdb_firebase_analytics_event_v1,
        name = "stdb_firebase_analytics_event_v1",
        private,
        cache_policy = required_on_disk
    )]
    pub struct StdbFirebaseAnalyticsEventV1 {
        #[primary_key]
        #[auto_inc]
        pub id: u64,
        #[index(btree)]
        pub app_instance_id: String,
        pub body: String,
        #[index(btree)]
        pub expires_at: Timestamp,
        #[index(btree)]
        pub available_at: Timestamp,
        pub attempts: u8,
    }
}

use table::{StdbFirebaseAnalyticsEventV1, stdb_firebase_analytics_event_v1};

/// Adds server-owned analytics events to the outbox from a reducer.
pub trait FirebaseAnalyticsExt {
    /// Queues a custom event in the current transaction and returns its outbox ID.
    ///
    /// Call only after checking analytics consent and binding the SDK app instance ID to the caller.
    /// Returns a rate-limit error when the outbox is full.
    fn queue_firebase_event(&self, app_instance_id: &str, name: &str, params: &Map<String, Value>) -> DbResult<u64>;

    /// Removes pending events for this app instance after consent is withdrawn.
    ///
    /// An already claimed event may still be sent. Only call for an instance the caller is authorized to manage.
    fn discard_firebase_events(&self, app_instance_id: &str);
}

impl FirebaseAnalyticsExt for ReducerContext {
    fn queue_firebase_event(&self, app_instance_id: &str, name: &str, params: &Map<String, Value>) -> DbResult<u64> {
        let body = event_body(self.timestamp, app_instance_id, name, params)?;
        enqueue(self, app_instance_id, body, self.timestamp + MAX_AGE)
    }

    fn discard_firebase_events(&self, app_instance_id: &str) {
        self.db
            .stdb_firebase_analytics_event_v1()
            .app_instance_id()
            .delete(app_instance_id);
    }
}

fn enqueue(ctx: &ReducerContext, app_instance_id: &str, body: String, expires_at: Timestamp) -> DbResult<u64> {
    let outbox = ctx.db.stdb_firebase_analytics_event_v1();
    if outbox.count() >= CAPACITY {
        return Err(DbError::RateLimited("Firebase Analytics outbox is full".into()));
    }

    outbox
        .try_insert(StdbFirebaseAnalyticsEventV1 {
            id: 0,
            app_instance_id: app_instance_id.into(),
            body,
            expires_at,
            available_at: ctx.timestamp,
            attempts: 0,
        })
        .map(|row| row.id)
        .map_err(|_| DbError::internal("failed to queue Firebase Analytics event"))
}

fn validate_app_instance_id(app_instance_id: &str) -> DbResult<()> {
    validate()
        .string()
        .name("app_instance_id")
        .range(1..=256)
        .max_bytes(256)
        .validate(app_instance_id)?;
    if !app_instance_id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(ValidationError::field_invalid(
            "app_instance_id",
            "must be a Firebase SDK app instance ID",
        ));
    }
    Ok(())
}

fn event_body(timestamp: Timestamp, app_instance_id: &str, name: &str, params: &Map<String, Value>) -> DbResult<String> {
    validate_app_instance_id(app_instance_id)?;
    validate_event_name(name)?;
    if params.len() > 25 {
        return Err(ValidationError::field_too_large("event.params", 25));
    }
    for (key, value) in params {
        validate_name("event parameter name", key)?;
        match value {
            Value::String(text) => {
                validate()
                    .string()
                    .name("event parameter value")
                    .range(0..=100)
                    .validate(text)?;
            },
            Value::Number(_) => {},
            _ => {
                return Err(ValidationError::field_invalid(
                    "event parameter value",
                    "must be a string or number",
                ));
            },
        }
    }

    Ok(json!({
        "app_instance_id": app_instance_id,
        "timestamp_micros": timestamp.to_micros_since_unix_epoch(),
        "consent": { "ad_user_data": "DENIED", "ad_personalization": "DENIED" },
        "events": [{ "name": name, "params": params }],
    })
    .to_string())
}

fn validate_event_name(name: &str) -> DbResult<()> {
    validate_name("event name", name)?;
    if matches!(
        name,
        "ad_activeview"
            | "ad_click"
            | "ad_exposure"
            | "ad_query"
            | "ad_reward"
            | "adunit_exposure"
            | "app_clear_data"
            | "app_exception"
            | "app_install"
            | "app_remove"
            | "app_store_refund"
            | "app_update"
            | "app_upgrade"
            | "dynamic_link_app_open"
            | "dynamic_link_app_update"
            | "dynamic_link_first_open"
            | "error"
            | "first_open"
            | "first_visit"
            | "notification_dismiss"
            | "notification_foreground"
            | "notification_open"
            | "notification_receive"
            | "notification_send"
            | "os_update"
            | "session_start"
            | "user_engagement"
    ) {
        return Err(ValidationError::field_invalid(
            "event name",
            "is reserved by Firebase Measurement Protocol",
        ));
    }
    Ok(())
}

fn validate_name(field: &str, name: &str) -> DbResult<()> {
    if name.len() > 40
        || !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        || ["firebase_", "ga_", "google_"].iter().any(|prefix| name.starts_with(prefix))
    {
        return Err(ValidationError::field_invalid(
            field,
            "must start with a letter, use at most 40 ASCII letters, digits or underscores, and avoid reserved prefixes",
        ));
    }
    Ok(())
}

/// Removes expired rows and delivers up to four eligible outbox rows to one Firebase app stream.
///
/// Call from an app-owned scheduled procedure. Pass the Firebase app ID and Measurement Protocol secret from the
/// module environment, or `None` to pause delivery while still removing up to 64 expired rows per invocation.
/// The drain requires internal access and performs HTTP between the claim and settlement transactions.
pub fn drain_firebase_events(ctx: &mut ProcedureContext, credentials: Option<(&str, &str)>) -> DbResult<()> {
    ctx.require_internal_access()?;
    let endpoint = prepare_delivery(credentials, |limit| {
        ctx.with_tx(|tx| {
            let outbox = tx.db.stdb_firebase_analytics_event_v1();
            let expired_ids: Vec<_> = outbox
                .expires_at()
                .filter(..=tx.timestamp)
                .take(limit)
                .map(|row| row.id)
                .collect();
            for id in expired_ids {
                outbox.id().delete(id);
            }
        });
    })?;
    let Some(endpoint) = endpoint else {
        return Ok(());
    };
    ctx.try_with_tx(|tx| telemetry::stage_events(tx))?;
    for _ in 0..DRAIN_LIMIT {
        let Some(claim) = ctx.with_tx(|tx| {
            let outbox = tx.db.stdb_firebase_analytics_event_v1();
            let mut row = outbox.available_at().filter(..=tx.timestamp).next()?;
            if row.expires_at <= tx.timestamp || row.attempts >= MAX_ATTEMPTS || telemetry::has_legacy_binding(tx, &row) {
                outbox.id().delete(row.id);
                return Some(None);
            }

            row.attempts += 1;
            row.available_at = tx.timestamp + LEASE;
            Some(Some(outbox.id().update(row)))
        }) else {
            break;
        };
        let Some(claim) = claim else {
            log::warn!("Firebase Analytics dropped an expired, exhausted or pre-migration event");
            continue;
        };

        let outcome = transport::send(&endpoint, claim.body, |request| {
            ctx.http
                .send(request)
                .map(|response| response.status().as_u16())
                .map_err(|_| ())
        });

        let dropped = ctx.with_tx(|tx| {
            let outbox = tx.db.stdb_firebase_analytics_event_v1();
            let Some(mut row) = outbox.id().find(claim.id) else {
                return false;
            };
            if row.attempts != claim.attempts {
                return false;
            }

            let retry_at = tx.timestamp + retry_delay(row.attempts);
            if outcome == transport::Outcome::Retry && row.attempts < MAX_ATTEMPTS && retry_at < row.expires_at {
                row.available_at = retry_at;
                outbox.id().update(row);
                return false;
            }
            outbox.id().delete(row.id);
            outcome != transport::Outcome::Received
        });
        if dropped {
            log::warn!("Firebase Analytics dropped an undelivered event");
        }
    }
    Ok(())
}

fn retry_delay(attempt: u8) -> Duration {
    Duration::from_secs(30 * 2_u64.pow(u32::from(attempt.saturating_sub(1))))
}

fn prepare_delivery(credentials: Option<(&str, &str)>, expire_batch: impl FnOnce(usize)) -> DbResult<Option<String>> {
    expire_batch(EXPIRY_LIMIT);
    credentials
        .map(|(app_id, secret)| transport::endpoint(app_id, secret))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_delivery_expires_a_bounded_batch_and_recovers_capacity() -> DbResult<()> {
        let mut expired = CAPACITY - 1;
        let live = 1;
        let endpoint = prepare_delivery(None, |limit| {
            expired = expired.saturating_sub(limit as u64);
        })?;

        assert_eq!(endpoint, None);
        assert_eq!(expired + live, CAPACITY - EXPIRY_LIMIT as u64);
        assert!(expired + live < CAPACITY);
        Ok(())
    }

    #[test]
    fn malformed_credentials_do_not_skip_expiry_cleanup() {
        let mut cleaned = false;
        let outcome = prepare_delivery(Some(("", "test")), |_| cleaned = true);

        assert!(cleaned);
        assert!(outcome.is_err());
    }
}
