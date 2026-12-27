# stdb-telemetry

Record typed reducer telemetry in SpacetimeDB. A module that adds only this crate stores events locally and makes no
outbound requests. Add external adapters separately, such as `stdb-firebase-analytics`.

```rust,ignore
use std::collections::BTreeMap;
use stdb_telemetry::{TelemetryExt, TelemetryValue};

ctx.set_telemetry_user_properties(BTreeMap::from([
    ("experience".into(), TelemetryValue::Text("new".into())),
]))?;
ctx.telemetry_service("tutorial.step", TelemetryValue::Integer(3))?;
```

The built-in backend records events for the reducer sender. The app chooses which reducers record metrics and which
properties belong in telemetry. The first event creates an empty snapshot if necessary. Imports of the table accessors
let the app query events and build its own authorized views. All tables are private. Keep sensitive data out of metric
values and properties.

Each event links to the snapshot active when the event was recorded. Changing properties archives the old snapshot
only if events reference it. Returning to a previous set reactivates its original snapshot ID. App-owned retention
logic can call `delete_telemetry_event` to remove an event and prune its inactive snapshot if the last reference is
gone. Use the API for writes to preserve these invariants. Event and snapshot mutations participate in the reducer's
transaction.

The snapshot ID uses the first 128 bits of BLAKE3 over a versioned domain, the identity bytes, the property count and
the alphabetically ordered property entries. Keys and text are UTF-8 with big-endian byte lengths. Values have distinct
type tags and fixed-width encodings for numbers. Floating-point values must be finite and both zero signs encode as
zero. The UUID version and variant are set to v4 and RFC 4122. Before reusing an ID, the library checks its identity
and full property contents.

A backend reads bounded batches via `telemetry_events_after` and reads snapshots with `telemetry_properties`. It owns
its configuration, checkpoint and delivery state. Commit staging and checkpoint changes together, then perform
network calls outside that transaction. Firebase uses this pattern. Missing configuration, rejected events and failed
requests leave canonical telemetry intact.
