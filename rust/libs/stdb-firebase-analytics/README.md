# stdb-firebase-analytics

Queue Firebase app-stream events in a SpacetimeDB reducer and deliver them via GA4 Measurement Protocol from a scheduled
procedure. The crate uses the outgoing HTTP API on SpacetimeDB 2.19. The example module under
`rust/examples/firebase-analytics` wires up one Firebase app stream per database.

## Setup

1. Enable Google Analytics for the Firebase project. Copy the Firebase App ID from Firebase project settings and create
   a Measurement Protocol API secret for that app's data stream under Google Analytics Admin > Data streams.
2. Add `stdb-firebase-analytics` to the module and declare `FIREBASE_ANALYTICS_APP_ID` and
   `FIREBASE_ANALYTICS_API_SECRET` in its `#[spacetimedb::env]` struct. Supply both in the publish environment, or update
   them with `spacetime publish --env-only <database>` after setting the values in your shell. Keep local configuration
   with secrets outside source control. The API secret travels in the HTTPS query string required by Google, so keep
   request URLs out of HTTP tracing, egress logs and telemetry.
3. Copy the example's private interval schedule and procedure. Its drain pauses while either environment value is
   absent. Add your own enqueue calls in the reducers that own the events. When adding this schedule to an existing
   database, install the singleton interval with an internal migration reducer as the init reducer runs only on creation.
   Use a separate database or clear the queue before switching the Firebase App ID to another stream.

## Telemetry adapter

Record metrics with `stdb_telemetry::TelemetryExt::telemetry_service`. Local history is enabled by default, including
when the Firebase environment is unset. The example's `complete_tutorial_step` records `tutorial.step` with an integer
step value. After publishing it without any credentials, call `complete_tutorial_step` and inspect the private
`stdb_telemetry_event_v1` table using the database owner's SQL access.

To turn on dispatch, set the two Firebase environment variables and set `TELEMETRY_OPERATOR_ID` to the example
operator's SpacetimeDB identity as lowercase hex. Use the example's `configure_analytics_mapping` to store a mapping
for `tutorial.step` with event `tutorial_step_completed`, value parameter `step`, and an empty property list. The
operator can also select specific snapshot properties and rename them to event parameters. Only explicitly mapped
fields enter the request. The adapter maps booleans to 0 or 1. Choose custom Firebase names and supported values,
and verify event-specific requirements using Google's validation endpoint.

Call `configure_analytics_consent` with the user's identity and verified Firebase SDK app instance ID after consent.
Pass no instance ID to revoke the binding and discard pending Firebase sends. The example trusts the configured
operator to verify this binding. Production apps must enforce their own consent and installation ownership rules.
A grant or installation change captures the latest durable telemetry event ID in that transaction. Events recorded
before that boundary are skipped, including earlier calls in the same reducer. Events recorded after the grant in
the same reducer can be sent. Reapply timestamp-only grants from an earlier draft before resuming delivery. Their
queued sends are discarded because their ordering cannot be verified.

The scheduled procedure takes up to 64 canonical events per staging pass. It persists its own checkpoint with the
translated outbox entries. Missing mappings, missing consent and invalid payloads skip external delivery. A full
outbox leaves the checkpoint before the next event needing delivery. Changing a mapping affects events that have not
yet been staged, and skipped events remain available locally. Without credentials, staging pauses and the existing
expiry pass still runs. Only events less than 24 hours old are staged. Delivery never deletes canonical events.

## Direct enqueue after consent

Read the app instance ID from the Firebase Analytics SDK on the device. Forward the exact ID for the active installation
over an authenticated channel and bind it to the caller before using it. A Firebase App ID identifies the stream. The
app instance ID identifies one installation and can change when analytics data is reset. A Firebase Installation ID,
authentication UID or randomly generated server ID cannot substitute for it.

Only enqueue for users who permit analytics collection. The app owns this check and must enforce it even when an event
originates entirely on the server. For advertising, this crate explicitly sends `DENIED` for both `ad_user_data` and
`ad_personalization`. Call `discard_firebase_events` in the transaction that processes withdrawal for an installation
to remove pending events. An event already claimed by a procedure may still reach Google.

Use `FirebaseAnalyticsExt::queue_firebase_event` with a name chosen by your server and a `serde_json::Map<String, Value>`
of approved string or number parameters. For example, after a reducer has verified consent and completed a tutorial
step:

```rust,ignore
use stdb_firebase_analytics::FirebaseAnalyticsExt;

let params = serde_json::Map::from_iter([("step".into(), serde_json::json!(3))]);
ctx.queue_firebase_event(&instance_id, "tutorial_step_completed", &params)?;
```

Keep personal and sensitive data out of event names and parameters. The queue is private and still readable by operators
with privileged database access. For session attribution, supply the active Firebase SDK session ID as `session_id`.
Google's event-specific requirements and reserved names still apply. Validate the event shape with Google's
[validation endpoint](https://developers.google.com/analytics/devguides/collection/protocol/ga4/validating-events?client_type=firebase)
before sending traffic.

## Delivery behavior

The outbox holds up to 1,024 events per database. Enqueue returns `E429` when full. Decide whether to propagate that
error and roll back the enclosing reducer or continue without analytics. The event timestamp is the enqueue transaction's
timestamp. The drain starts at most five attempts per event and removes up to 64 expired rows per tick.
The expiry pass runs even when delivery is paused or credentials are missing or invalid. Unexpired events remain
eligible for delivery for up to 24 hours.

A drain claims up to four rows per invocation, each in a committed transaction before making a POST with a five-second
timeout. The lease prevents another invocation from claiming the same row during normal operation and lets abandoned
claims recover after 185 seconds. Settlement checks the attempt number so an old invocation cannot remove or modify a
newer claim. A clock advance or a stalled invocation beyond the lease can still permit overlapping sends.

Transport errors, HTTP 408, 429 and 5xx retry with exponential delays starting at 30 seconds. Other non-2xx responses
drop the event. A 2xx means Google received the request and does not confirm event validation, ingestion or attribution.
If a request reaches Google but the response or settlement is lost, a retry can deliver it twice. The outbox provides
bounded best-effort delivery. It does not guarantee exactly-once delivery or that every queued event is ingested.

Use a test Firebase app stream and an analytics-enabled test device for a live smoke test. Verify credentials, enable
`debug_mode` and include `engagement_time_msec` and the active `session_id` on a test event, then check DebugView
following Google's [verification guide](https://developers.google.com/analytics/devguides/collection/protocol/ga4/verify-implementation?client_type=firebase).
