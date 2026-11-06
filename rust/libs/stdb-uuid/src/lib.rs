use spacetimedb::ReducerContext;
pub use spacetimedb::Uuid;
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
}

impl UuidExt for ReducerContext {
    fn try_uuid_v4(&self) -> DbResult<Uuid> {
        self.new_uuid_v4().map_internal_ctx("failed to generate uuid v4")
    }

    fn try_uuid_v7(&self) -> DbResult<Uuid> {
        self.new_uuid_v7().map_internal_ctx("failed to generate uuid v7")
    }
}
