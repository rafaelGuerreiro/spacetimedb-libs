//! Store typed telemetry and immutable property snapshots in SpacetimeDB.
use spacetimedb::{Identity, ReducerContext, SpacetimeType, Table, Timestamp, Uuid};
use std::collections::BTreeMap;
use stdb_error::{DbError, DbResult};
use stdb_validate::{ValidationError, validate};

mod rows;
use rows::{EventWatermark, stdb_telemetry_event_watermark_v1};
pub use rows::{
    StdbTelemetryEventV1, StdbTelemetryInactiveUserPropertiesV1, StdbTelemetryUserPropertiesV1, stdb_telemetry_event_v1,
    stdb_telemetry_inactive_user_properties_v1, stdb_telemetry_user_properties_v1,
};

/// A supported telemetry metric or property value.
#[derive(Clone, Debug, PartialEq, SpacetimeType)]
pub enum TelemetryValue {
    /// A truth value.
    Bool(bool),
    /// A signed integer.
    Integer(i64),
    /// A finite floating-point value.
    Float(f64),
    /// A UTF-8 string of up to 1,024 bytes.
    Text(String),
}

impl TelemetryValue {
    fn validate(&self, field: &str) -> DbResult<()> {
        match self {
            Self::Float(value) if !value.is_finite() => Err(ValidationError::field_invalid(field, "must be finite")),
            Self::Text(value) => {
                validate().string().name(field).max_bytes(1024).validate(value)?;
                Ok(())
            },
            _ => Ok(()),
        }
    }

    fn encode(&self, hash: &mut blake3::Hasher) {
        match self {
            Self::Bool(value) => {
                hash.update(&[0, u8::from(*value)]);
            },
            Self::Integer(value) => {
                hash.update(&[1]);
                hash.update(&value.to_be_bytes());
            },
            Self::Float(value) => {
                hash.update(&[2]);
                hash.update(&float_bits(*value).to_be_bytes());
            },
            Self::Text(value) => {
                hash.update(&[3]);
                hash_string(hash, value);
            },
        }
    }
}

fn float_bits(value: f64) -> u64 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

fn hash_string(hash: &mut blake3::Hasher, value: &str) {
    hash.update(&(value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}

/// One property in the canonical snapshot, sorted by key.
#[derive(Clone, Debug, PartialEq, SpacetimeType)]
pub struct TelemetryProperty {
    /// Property key.
    pub key: String,
    /// Typed property value.
    pub value: TelemetryValue,
}

fn snapshot_id(identity: Identity, properties: &[TelemetryProperty]) -> Uuid {
    let mut hash = blake3::Hasher::new();
    hash.update(b"stdb.telemetry.user_properties.v1\0");
    hash.update(&identity.to_byte_array());
    hash.update(&(properties.len() as u64).to_be_bytes());
    for property in properties {
        hash_string(&mut hash, &property.key);
        property.value.encode(&mut hash);
    }
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash.finalize().as_bytes()[..16]);
    Uuid::from_random_bytes_v4(bytes)
}

/// Reducer helpers for the built-in local telemetry backend.
pub trait TelemetryExt {
    /// Records a metric for the reducer sender and returns its local event ID.
    fn telemetry_service(&self, metric: &str, value: TelemetryValue) -> DbResult<u64>;

    /// Replaces the sender's active properties, reusing an identical snapshot when possible.
    fn set_telemetry_user_properties(&self, properties: BTreeMap<String, TelemetryValue>) -> DbResult<Uuid>;
}

impl TelemetryExt for ReducerContext {
    fn telemetry_service(&self, metric: &str, value: TelemetryValue) -> DbResult<u64> {
        validate()
            .string()
            .name("metric")
            .range(1..=128)
            .max_bytes(128)
            .validate(metric)?;
        value.validate("metric value")?;
        let identity = self.sender();
        let snapshot_id = match self.db.stdb_telemetry_user_properties_v1().identity().find(identity) {
            Some(active) => active.snapshot_id,
            None => self.set_telemetry_user_properties(BTreeMap::new())?,
        };
        let event = self.db.stdb_telemetry_event_v1().insert(StdbTelemetryEventV1 {
            id: 0,
            identity,
            snapshot_id,
            recorded_at: self.timestamp,
            metric: metric.into(),
            value,
        });
        let watermarks = self.db.stdb_telemetry_event_watermark_v1();
        let watermark = EventWatermark {
            id: 1,
            last_event: event.id,
        };
        if watermarks.id().find(1).is_some() {
            watermarks.id().update(watermark);
        } else {
            watermarks.insert(watermark);
        }
        Ok(event.id)
    }

    fn set_telemetry_user_properties(&self, properties: BTreeMap<String, TelemetryValue>) -> DbResult<Uuid> {
        let properties = canonical_properties(properties)?;
        let identity = self.sender();
        let desired = snapshot_id(identity, &properties);
        let active = self.db.stdb_telemetry_user_properties_v1();
        let inactive = self.db.stdb_telemetry_inactive_user_properties_v1();
        let current = active.identity().find(identity);

        if let Some(matching) = active.snapshot_id().find(desired) {
            ensure_same_snapshot(identity, &properties, matching.identity, &matching.properties)?;
            return Ok(desired);
        }
        if let Some(matching) = inactive.snapshot_id().find(desired) {
            ensure_same_snapshot(identity, &properties, matching.identity, &matching.properties)?;
        }

        let replacement = StdbTelemetryUserPropertiesV1 {
            identity,
            snapshot_id: desired,
            properties,
        };
        if let Some(previous) = current {
            let referenced = is_referenced(self, previous.snapshot_id);
            if let Some(archived) = archive(previous, referenced) {
                inactive.insert(archived);
            }
            active.identity().update(replacement);
        } else {
            active.insert(replacement);
        }
        inactive.snapshot_id().delete(desired);
        Ok(desired)
    }
}

fn canonical_properties(properties: BTreeMap<String, TelemetryValue>) -> DbResult<Vec<TelemetryProperty>> {
    if properties.len() > 64 {
        return Err(ValidationError::field_too_large("telemetry properties", 64));
    }
    properties
        .into_iter()
        .map(|(key, value)| {
            validate()
                .string()
                .name("property key")
                .range(1..=128)
                .max_bytes(128)
                .validate(&key)?;
            value.validate("property value")?;
            Ok(TelemetryProperty { key, value })
        })
        .collect()
}

fn ensure_same_snapshot(
    identity: Identity,
    properties: &[TelemetryProperty],
    stored_identity: Identity,
    stored_properties: &[TelemetryProperty],
) -> DbResult<()> {
    if identity != stored_identity || properties != stored_properties {
        return Err(DbError::Conflict("telemetry property snapshot ID collision".into()));
    }
    Ok(())
}

fn is_referenced(ctx: &ReducerContext, snapshot_id: Uuid) -> bool {
    ctx.db
        .stdb_telemetry_event_v1()
        .snapshot_id()
        .filter(snapshot_id)
        .next()
        .is_some()
}

/// Deletes the event and its inactive snapshot if this was the last reference.
///
/// Call only from app-owned retention logic or after checking authorization.
pub fn delete_telemetry_event(ctx: &ReducerContext, event_id: u64) -> bool {
    let events = ctx.db.stdb_telemetry_event_v1();
    let Some(row) = events.id().find(event_id) else {
        return false;
    };
    events.id().delete(event_id);
    if !is_referenced(ctx, row.snapshot_id) {
        ctx.db
            .stdb_telemetry_inactive_user_properties_v1()
            .snapshot_id()
            .delete(row.snapshot_id);
    }
    true
}

/// Looks up an event's properties across active and archived snapshots.
pub fn telemetry_properties(ctx: &ReducerContext, snapshot_id: Uuid) -> Option<Vec<TelemetryProperty>> {
    ctx.db
        .stdb_telemetry_user_properties_v1()
        .snapshot_id()
        .find(snapshot_id)
        .map(|row| row.properties)
        .or_else(|| {
            ctx.db
                .stdb_telemetry_inactive_user_properties_v1()
                .snapshot_id()
                .find(snapshot_id)
                .map(|row| row.properties)
        })
}

/// Gets the durable high-water mark, including events recorded earlier in this transaction.
///
/// Use this to capture the boundary for a new external-delivery grant. Pruning events does not change it.
pub fn telemetry_event_watermark(ctx: &ReducerContext) -> u64 {
    let watermarks = ctx.db.stdb_telemetry_event_watermark_v1();
    if let Some(watermark) = watermarks.id().find(1) {
        return watermark.last_event;
    }

    // A module may have recorded events before the watermark table was added.
    let last_event = ctx
        .db
        .stdb_telemetry_event_v1()
        .iter()
        .map(|event| event.id)
        .max()
        .unwrap_or(0);
    watermarks.insert(EventWatermark { id: 1, last_event });
    last_event
}

/// Reads the next events for an independent backend, in ascending event ID order.
///
/// Keep a backend-owned checkpoint and update it in the same transaction as staging delivery work.
pub fn telemetry_events_after(ctx: &ReducerContext, last_id: u64, limit: usize) -> Vec<StdbTelemetryEventV1> {
    let Some(start) = last_id.checked_add(1) else {
        return Vec::new();
    };
    ctx.db
        .stdb_telemetry_event_v1()
        .event_order()
        .filter(start..)
        .take(limit)
        .collect()
}

fn archive(previous: StdbTelemetryUserPropertiesV1, referenced: bool) -> Option<StdbTelemetryInactiveUserPropertiesV1> {
    referenced.then_some(StdbTelemetryInactiveUserPropertiesV1 {
        snapshot_id: previous.snapshot_id,
        identity: previous.identity,
        properties: previous.properties,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_id_is_order_independent_but_typed_and_identity_scoped() -> DbResult<()> {
        let identity = Identity::from_byte_array([1; 32]);
        let entries = [
            ("tier".into(), TelemetryValue::Integer(1)),
            ("paid".into(), TelemetryValue::Bool(true)),
        ];
        let forward = canonical_properties(BTreeMap::from_iter(entries.clone()))?;
        let reverse = canonical_properties(BTreeMap::from_iter(entries.into_iter().rev()))?;
        let id = snapshot_id(identity, &forward);
        assert_eq!(forward[0].key, "paid");
        assert_eq!(id, snapshot_id(identity, &reverse));
        assert_ne!(id, snapshot_id(Identity::from_byte_array([2; 32]), &forward));
        let changed = canonical_properties(BTreeMap::from_iter([
            ("paid".into(), TelemetryValue::Bool(true)),
            ("tier".into(), TelemetryValue::Text("1".into())),
        ]))?;
        assert_ne!(id, snapshot_id(identity, &changed));
        assert!(ensure_same_snapshot(identity, &forward, identity, &changed).is_err());
        let text = id.to_string();
        assert_eq!(text.as_bytes()[14], b'4');
        assert!(matches!(text.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
        Ok(())
    }

    #[test]
    fn referenced_snapshot_is_archived_and_identical_properties_resolve_to_it() -> DbResult<()> {
        let identity = Identity::from_byte_array([1; 32]);
        let props = BTreeMap::from_iter([("tier".into(), TelemetryValue::Integer(7))]);
        let properties = canonical_properties(props.clone())?;
        let id = snapshot_id(identity, &properties);
        let active = || StdbTelemetryUserPropertiesV1 {
            identity,
            snapshot_id: id,
            properties: properties.clone(),
        };
        let Some(archived) = archive(active(), true) else {
            return Err(DbError::internal("referenced snapshot was dropped"));
        };
        let restored = canonical_properties(props)?;
        assert_eq!(archived.snapshot_id, snapshot_id(identity, &restored));
        ensure_same_snapshot(identity, &restored, archived.identity, &archived.properties)?;
        assert!(archive(active(), false).is_none());
        Ok(())
    }
}
