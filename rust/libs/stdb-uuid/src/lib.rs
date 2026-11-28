use spacetimedb::ReducerContext;
pub use spacetimedb::Uuid;
use std::fmt::Display;
use stdb_error::{DbResult, ResultExt};

/// Uuid generators on top of the SDK's `new_uuid_*`, which return `anyhow::Result`.
///
/// The `uuid_*` variants panic on failure. A panic rolls back the reducer's transaction,
/// so use them where a failed RNG read can't be handled anyway.
pub trait UuidExt {
    /// Random uuid v4
    fn try_uuid_v4(&self) -> DbResult<Uuid>;

    /// Sortable, timestamp based uuid v7
    fn try_uuid_v7(&self) -> DbResult<Uuid>;

    /// Random uuid v4. Panics if the generator fails.
    fn uuid_v4(&self) -> Uuid {
        self.try_uuid_v4().unwrap_or_else(|err| panic!("{err}"))
    }

    /// Sortable, timestamp based uuid v7. Panics if the generator fails.
    fn uuid_v7(&self) -> Uuid {
        self.try_uuid_v7().unwrap_or_else(|err| panic!("{err}"))
    }

    /// Sortable uuid v7 for an entity's primary key. The error message names the entity.
    fn try_new_uuid_v7_for(&self, entity: &str) -> DbResult<Uuid>;

    /// Sortable uuid v7 for an entity's primary key. Panics, naming the entity, if the generator fails.
    fn new_uuid_v7_for(&self, entity: &str) -> Uuid {
        match self.try_new_uuid_v7_for(entity) {
            Ok(id) => id,
            // SAFETY: the SDK seeds a StdRng from the reducer timestamp and `from_counter_v7` always returns `Ok`,
            // so an error is an impossible invariant violation, not a recoverable failure. Panicking rolls back
            // the reducer's transaction, and the message names the entity to locate the call site.
            Err(err) => panic!("{err}"),
        }
    }
}

fn map_entity_uuid<E: Display>(entity: &str, generated: Result<Uuid, E>) -> DbResult<Uuid> {
    generated.map_internal_ctx(format!("failed to generate uuid v7 for {entity}"))
}

impl UuidExt for ReducerContext {
    fn try_uuid_v4(&self) -> DbResult<Uuid> {
        self.new_uuid_v4().map_internal_ctx("failed to generate uuid v4")
    }

    fn try_uuid_v7(&self) -> DbResult<Uuid> {
        self.new_uuid_v7().map_internal_ctx("failed to generate uuid v7")
    }

    fn try_new_uuid_v7_for(&self, entity: &str) -> DbResult<Uuid> {
        map_entity_uuid(entity, self.new_uuid_v7())
    }
}

#[cfg(test)]
mod tests {
    use super::{UuidExt, map_entity_uuid};
    use spacetimedb::{ReducerContext, Timestamp};
    use stdb_error::DbError;

    #[test]
    fn entity_ids_are_v7_unique_and_ordered_within_one_reducer() {
        let ctx = ReducerContext::__dummy();
        let first = ctx.new_uuid_v7_for("record");
        let second = ctx.try_new_uuid_v7_for("record").unwrap();

        assert_eq!(first.to_string().chars().nth(14), Some('7'));
        assert_eq!(second.to_string().chars().nth(14), Some('7'));
        assert!(first < second);
    }

    #[test]
    fn entity_ids_replay_from_the_same_reducer_timestamp() {
        let mut first_ctx = ReducerContext::__dummy();
        let mut replay_ctx = ReducerContext::__dummy();
        let timestamp = Timestamp::from_micros_since_unix_epoch(1_000_000);
        first_ctx.timestamp = timestamp;
        replay_ctx.timestamp = timestamp;

        for _ in 0..4 {
            assert_eq!(first_ctx.new_uuid_v7_for("record"), replay_ctx.new_uuid_v7_for("record"));
        }
    }

    #[test]
    fn generation_failure_is_an_internal_error_naming_the_entity() {
        let err = map_entity_uuid("campaign", Err("rng unavailable")).unwrap_err();

        assert!(matches!(err, DbError::Internal(_)));
        let message = err.to_string();
        assert!(message.contains("campaign"), "{message}");
        assert!(message.contains("rng unavailable"), "{message}");
    }
}
