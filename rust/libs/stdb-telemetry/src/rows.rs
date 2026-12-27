#![allow(
    missing_docs,
    unused_qualifications,
    reason = "the table macros generate undocumented accessor traits with fully qualified paths"
)]

use super::{Identity, TelemetryProperty, TelemetryValue, Timestamp, Uuid};
use spacetimedb::table;

/// Canonical event history retained independently of provider delivery.
#[table(
    accessor = stdb_telemetry_event_v1,
    name = "stdb_telemetry_event_v1",
    private,
    cache_policy = required_on_disk,
    index(accessor = event_order, btree(columns = [id, recorded_at]))
)]
pub struct StdbTelemetryEventV1 {
    /// Monotonic event identifier.
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    /// Identity for which the reducer recorded this event.
    #[index(btree)]
    pub identity: Identity,
    /// Immutable snapshot referenced by this event.
    #[index(btree)]
    pub snapshot_id: Uuid,
    /// Transaction timestamp.
    pub recorded_at: Timestamp,
    /// App-defined metric name.
    pub metric: String,
    /// App-defined typed value.
    pub value: TelemetryValue,
}

/// One active property snapshot per identity.
#[table(
    accessor = stdb_telemetry_user_properties_v1,
    name = "stdb_telemetry_user_properties_v1",
    private,
    cache_policy = required_on_disk
)]
pub struct StdbTelemetryUserPropertiesV1 {
    /// Identity for which this snapshot is active.
    #[primary_key]
    pub identity: Identity,
    /// Content-derived snapshot identifier.
    #[unique]
    pub snapshot_id: Uuid,
    /// Property entries in canonical key order.
    pub properties: Vec<TelemetryProperty>,
}

/// Previously active snapshots retained while referenced by telemetry.
#[table(
    accessor = stdb_telemetry_inactive_user_properties_v1,
    name = "stdb_telemetry_inactive_user_properties_v1",
    private,
    cache_policy = required_on_disk
)]
pub struct StdbTelemetryInactiveUserPropertiesV1 {
    /// Content-derived snapshot identifier.
    #[primary_key]
    pub snapshot_id: Uuid,
    /// Identity that owned the snapshot.
    pub identity: Identity,
    /// Property entries in canonical key order.
    pub properties: Vec<TelemetryProperty>,
}

#[table(
    accessor = stdb_telemetry_event_watermark_v1,
    name = "stdb_telemetry_event_watermark_v1",
    private,
    cache_policy = required_on_disk
)]
pub struct EventWatermark {
    #[primary_key]
    pub id: u8,
    pub last_event: u64,
}
