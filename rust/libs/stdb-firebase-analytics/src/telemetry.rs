//! Translate canonical telemetry to Firebase at delivery time.

use crate::{FirebaseAnalyticsExt, MAX_AGE, enqueue, event_body, validate_app_instance_id, validate_event_name, validate_name};
use serde_json::{Map, Value, json};
use spacetimedb::{Identity, ReducerContext, SpacetimeType, Table, Timestamp};
use std::collections::BTreeSet;
use stdb_error::{DbError, DbResult};
use stdb_telemetry::{StdbTelemetryEventV1, TelemetryProperty, TelemetryValue, telemetry_events_after, telemetry_properties};
use stdb_validate::{ValidationError, validate};

const STAGING_LIMIT: usize = 64;

/// Copies one explicitly approved property into a Firebase event parameter.
#[derive(Clone, Debug, SpacetimeType)]
pub struct FirebasePropertyMapping {
    /// Source property key.
    pub property: String,
    /// Firebase parameter name.
    pub parameter: String,
}

/// Mapping for one telemetry metric.
#[derive(Clone, Debug, SpacetimeType)]
pub struct FirebaseTelemetryMapping {
    /// Firebase custom event name.
    pub event: String,
    /// Parameter that receives the typed metric value, if configured.
    pub value_parameter: Option<String>,
    /// Properties explicitly allowed into the Firebase payload.
    pub properties: Vec<FirebasePropertyMapping>,
}

#[expect(unused_qualifications, reason = "the table macro generates fully qualified paths")]
mod tables {
    use super::{FirebaseTelemetryMapping, Identity, Timestamp};
    use spacetimedb::table;

    #[table(
        accessor = stdb_firebase_analytics_mapping_v1,
        name = "stdb_firebase_analytics_mapping_v1",
        private,
        cache_policy = required_on_disk
    )]
    pub struct Mapping {
        #[primary_key]
        pub metric: String,
        pub mapping: FirebaseTelemetryMapping,
    }

    #[table(
        accessor = stdb_firebase_analytics_consent_v1,
        name = "stdb_firebase_analytics_consent_v1",
        private,
        cache_policy = required_on_disk
    )]
    pub struct Consent {
        #[primary_key]
        pub identity: Identity,
        #[unique]
        pub app_instance_id: String,
        pub granted_at: Timestamp,
    }

    #[table(
        accessor = stdb_firebase_analytics_checkpoint_v1,
        name = "stdb_firebase_analytics_checkpoint_v1",
        private,
        cache_policy = required_on_disk
    )]
    pub struct Checkpoint {
        #[primary_key]
        pub id: u8,
        pub last_event: u64,
    }
}

use tables::{
    Checkpoint, Consent, Mapping, stdb_firebase_analytics_checkpoint_v1, stdb_firebase_analytics_consent_v1,
    stdb_firebase_analytics_mapping_v1,
};

/// Writes or removes a metric mapping. Call only from app logic that authorizes telemetry operators.
pub fn configure_firebase_mapping(
    ctx: &ReducerContext,
    metric: &str,
    mapping: Option<FirebaseTelemetryMapping>,
) -> DbResult<()> {
    validate()
        .string()
        .name("metric")
        .range(1..=128)
        .max_bytes(128)
        .validate(metric)?;
    let mappings = ctx.db.stdb_firebase_analytics_mapping_v1();
    let metric = metric.to_owned();
    let Some(mapping) = mapping else {
        mappings.metric().delete(&metric);
        return Ok(());
    };
    validate_mapping(&mapping)?;
    let row = Mapping { metric, mapping };
    if mappings.metric().find(&row.metric).is_some() {
        mappings.metric().update(row);
    } else {
        mappings.insert(row);
    }
    Ok(())
}

fn validate_mapping(mapping: &FirebaseTelemetryMapping) -> DbResult<()> {
    validate_event_name(&mapping.event)?;
    if mapping.properties.len() + usize::from(mapping.value_parameter.is_some()) > 25 {
        return Err(ValidationError::field_too_large("Firebase parameters", 25));
    }
    let mut parameters = BTreeSet::new();
    for parameter in mapping
        .value_parameter
        .iter()
        .chain(mapping.properties.iter().map(|binding| &binding.parameter))
    {
        validate_name("parameter name", parameter)?;
        if !parameters.insert(parameter) {
            return Err(ValidationError::field_duplicated("Firebase parameter name"));
        }
    }
    for binding in &mapping.properties {
        validate()
            .string()
            .name("property key")
            .range(1..=128)
            .max_bytes(128)
            .validate(&binding.property)?;
    }
    Ok(())
}

/// Grants consent for a verified SDK app instance, or withdraws it and discards pending sends.
///
/// The app must verify consent and the identity's entitlement to bind the SDK ID before granting it.
pub fn set_firebase_consent(ctx: &ReducerContext, identity: Identity, app_instance_id: Option<&str>) -> DbResult<()> {
    let consents = ctx.db.stdb_firebase_analytics_consent_v1();
    let previous = consents.identity().find(identity);
    let app_instance_id = app_instance_id.map(str::to_owned);
    if let Some(app_instance_id) = &app_instance_id {
        validate_app_instance_id(app_instance_id)?;
        if let Some(existing) = consents.app_instance_id().find(app_instance_id) {
            return if existing.identity == identity {
                Ok(())
            } else {
                Err(DbError::Conflict(
                    "Firebase app instance already bound to another identity".into(),
                ))
            };
        }
    }
    if let Some(previous) = previous {
        ctx.discard_firebase_events(&previous.app_instance_id);
        consents.identity().delete(identity);
    }
    if let Some(app_instance_id) = app_instance_id {
        consents.insert(Consent {
            identity,
            app_instance_id,
            granted_at: ctx.timestamp,
        });
    }
    Ok(())
}

pub(crate) fn stage_events(ctx: &ReducerContext) -> DbResult<()> {
    let checkpoints = ctx.db.stdb_firebase_analytics_checkpoint_v1();
    let existing = checkpoints.id().find(1);
    let start = existing.as_ref().map_or(0, |checkpoint| checkpoint.last_event);
    let mut last_event = start;
    for event in telemetry_events_after(ctx, start, STAGING_LIMIT) {
        match stage_event(ctx, &event) {
            Ok(()) => last_event = event.id,
            Err(DbError::RateLimited(_)) => break,
            Err(error) => return Err(error),
        }
    }
    if last_event != start {
        let checkpoint = Checkpoint { id: 1, last_event };
        if existing.is_some() {
            checkpoints.id().update(checkpoint);
        } else {
            checkpoints.insert(checkpoint);
        }
    }
    Ok(())
}

fn stage_event(ctx: &ReducerContext, event: &StdbTelemetryEventV1) -> DbResult<()> {
    let expires_at = event.recorded_at + MAX_AGE;
    if expires_at <= ctx.timestamp {
        return Ok(());
    }
    let Some(consent) = ctx.db.stdb_firebase_analytics_consent_v1().identity().find(event.identity) else {
        return Ok(());
    };
    if event.recorded_at < consent.granted_at {
        return Ok(());
    }
    let Some(mapping) = ctx.db.stdb_firebase_analytics_mapping_v1().metric().find(&event.metric) else {
        return Ok(());
    };
    let properties = telemetry_properties(ctx, event.snapshot_id)
        .ok_or_else(|| DbError::internal("telemetry event property snapshot is missing"))?;
    let Ok(body) = mapped_body(event, &mapping.mapping, &properties, &consent.app_instance_id) else {
        return Ok(());
    };
    enqueue(ctx, &consent.app_instance_id, body, expires_at)?;
    Ok(())
}

fn mapped_body(
    event: &StdbTelemetryEventV1,
    mapping: &FirebaseTelemetryMapping,
    properties: &[TelemetryProperty],
    app_instance_id: &str,
) -> DbResult<String> {
    let mut params = Map::new();
    if let Some(parameter) = &mapping.value_parameter {
        params.insert(parameter.clone(), firebase_value(&event.value));
    }
    for binding in &mapping.properties {
        if let Ok(index) = properties.binary_search_by(|property| property.key.cmp(&binding.property)) {
            params.insert(binding.parameter.clone(), firebase_value(&properties[index].value));
        }
    }
    event_body(event.recorded_at, app_instance_id, &mapping.event, &params)
}

fn firebase_value(value: &TelemetryValue) -> Value {
    match value {
        TelemetryValue::Bool(value) => json!(u8::from(*value)),
        TelemetryValue::Integer(value) => json!(value),
        TelemetryValue::Float(value) => json!(value),
        TelemetryValue::Text(value) => json!(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{Outcome, endpoint, send};
    use spacetimedb::{Uuid, sats::bsatn};

    #[test]
    fn persisted_mapping_translates_value_and_only_approved_properties() -> Result<(), Box<dyn std::error::Error>> {
        let timestamp = Timestamp::from_micros_since_unix_epoch(42);
        let event = StdbTelemetryEventV1 {
            id: 1,
            identity: Identity::from_byte_array([7; 32]),
            snapshot_id: Uuid::from_u128(1),
            recorded_at: timestamp,
            metric: "tutorial.step".into(),
            value: TelemetryValue::Integer(3),
        };
        let row = Mapping {
            metric: event.metric.clone(),
            mapping: FirebaseTelemetryMapping {
                event: "tutorial_step_completed".into(),
                value_parameter: Some("step".into()),
                properties: vec![FirebasePropertyMapping {
                    property: "experience".into(),
                    parameter: "player_experience".into(),
                }],
            },
        };
        validate_mapping(&row.mapping)?;
        let persisted = bsatn::to_vec(&row)?;
        let loaded: Mapping = bsatn::from_slice(&persisted)?;
        assert_eq!(loaded.metric, event.metric);
        let properties = [
            TelemetryProperty {
                key: "experience".into(),
                value: TelemetryValue::Text("new".into()),
            },
            TelemetryProperty {
                key: "private".into(),
                value: TelemetryValue::Text("omit".into()),
            },
        ];
        let body = mapped_body(&event, &loaded.mapping, &properties, "approved_device")?;
        let endpoint = endpoint("test_app", "example")?;
        let outcome = send(&endpoint, body, |post| {
            let parsed: Value = serde_json::from_str(post.body()).map_err(|_| ())?;
            assert_eq!(parsed["timestamp_micros"], 42);
            assert_eq!(parsed["app_instance_id"], "approved_device");
            assert_eq!(
                parsed["events"],
                json!([{
                    "name": "tutorial_step_completed",
                    "params": { "step": 3, "player_experience": "new" },
                }])
            );
            Ok(204)
        });
        assert_eq!(outcome, Outcome::Received);
        Ok(())
    }
}
