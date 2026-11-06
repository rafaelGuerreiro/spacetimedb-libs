# stdb-duration

Duration and `Timestamp` helpers for SpacetimeDB modules.

- `DurationExt` on `std::time::Duration`: `from_weeks_ext`, `from_days_ext`, `from_hours_ext`, `from_mins_ext`.
- `TimestampExt` on `spacetimedb::Timestamp`: `into_midnight()` truncates to 00:00 UTC of the same day.

```rust
use stdb_duration::{DurationExt, TimestampExt};
use std::time::Duration;

let expires_at = ctx.timestamp.into_midnight() + Duration::from_days_ext(7);
```
