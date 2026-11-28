//! Uuid v4 and v7 generation for reducers.

use spacetimedb::ReducerContext;
pub use spacetimedb::Uuid;
use std::fmt::Display;
use stdb_error::{DbError, DbResult, ResultExt};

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
    #[expect(
        clippy::panic,
        reason = "a failed uuid generator is unrecoverable and a panic rolls back the reducer"
    )]
    fn uuid_v4(&self) -> Uuid {
        self.try_uuid_v4().unwrap_or_else(|err| panic!("{err}"))
    }

    /// Sortable, timestamp based uuid v7. Panics if the generator fails.
    #[expect(
        clippy::panic,
        reason = "a failed uuid generator is unrecoverable and a panic rolls back the reducer"
    )]
    fn uuid_v7(&self) -> Uuid {
        self.try_uuid_v7().unwrap_or_else(|err| panic!("{err}"))
    }

    /// Sortable uuid v7 for an entity's primary key. The error message names the entity.
    fn try_new_uuid_v7_for(&self, entity: &str) -> DbResult<Uuid>;

    /// Sortable uuid v7 for an entity's primary key. Panics, naming the entity, if the generator fails.
    #[expect(
        clippy::panic,
        reason = "a failed uuid generator is unrecoverable and a panic rolls back the reducer"
    )]
    fn new_uuid_v7_for(&self, entity: &str) -> Uuid {
        match self.try_new_uuid_v7_for(entity) {
            Ok(id) => id,
            // SAFETY: a failure here means the reducer timestamp is before the unix epoch or the SDK's generator
            // broke its own invariants. Neither is recoverable by the caller, and a panic rolls back the reducer's
            // transaction. The message names the entity so the failing call site can be found.
            Err(err) => panic!("{err}"),
        }
    }
}

fn entity_uuid_v7(ctx: &ReducerContext, entity: &str) -> DbResult<Uuid> {
    if ctx.timestamp.to_micros_since_unix_epoch() < 0 {
        return Err(DbError::internal(format!(
            "failed to generate uuid v7 for {entity}: reducer timestamp is before the unix epoch"
        )));
    }
    map_entity_uuid(entity, ctx.new_uuid_v7())
}

fn map_entity_uuid<E: Display>(entity: &str, generated: Result<Uuid, E>) -> DbResult<Uuid> {
    generated.map_internal_ctx(format_args!("failed to generate uuid v7 for {entity}"))
}

impl UuidExt for ReducerContext {
    fn try_uuid_v4(&self) -> DbResult<Uuid> {
        self.new_uuid_v4().map_internal_ctx("failed to generate uuid v4")
    }

    fn try_uuid_v7(&self) -> DbResult<Uuid> {
        self.new_uuid_v7().map_internal_ctx("failed to generate uuid v7")
    }

    fn try_new_uuid_v7_for(&self, entity: &str) -> DbResult<Uuid> {
        entity_uuid_v7(self, entity)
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

    fn pre_epoch_ctx() -> ReducerContext {
        let mut ctx = ReducerContext::__dummy();
        ctx.timestamp = Timestamp::from_micros_since_unix_epoch(-1);
        ctx
    }

    #[test]
    fn try_variant_reports_pre_epoch_timestamp_with_the_entity() {
        let err = pre_epoch_ctx().try_new_uuid_v7_for("campaign").unwrap_err();

        assert!(matches!(err, DbError::Internal(_)));
        assert!(err.to_string().contains("campaign"), "{err}");
    }

    #[test]
    #[should_panic(expected = "failed to generate uuid v7 for campaign")]
    fn panicking_variant_names_the_entity_on_pre_epoch_timestamp() {
        pre_epoch_ctx().new_uuid_v7_for("campaign");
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
