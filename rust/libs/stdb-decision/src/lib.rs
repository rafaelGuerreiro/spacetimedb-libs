//! Jev and OpenAI Decisions API client for SpacetimeDB modules.
//!
//! A decision request is a piece of text (the "state") plus questions with a fixed answer shape: a
//! yes/no probability, one choice out of several, or a score on ordered levels. Both providers take
//! the same [`DecisionRequestV1`] and return the same [`DecisionResponseV1`].
//!
//! The crate never stores a key and never reads the environment itself. Your module finds the key, in its
//! environment (`spacetimedb::env`), in a private table of its own, or in both, and hands the crate a
//! [`DecisionCredentials`] for each call.
//!
//! There are two ways to ask:
//!
//! 1. **Procedures**: [`DecisionProcedureExt::decide`] makes the HTTP call inside your own procedure with the
//!    credentials you pass, and returns the answer.
//! 2. **Tables** (feature `queue`): [`DecisionQueueExt::request_decision`] queues the request from any
//!    reducer. A scheduled procedure makes the call, saves a [`StdbDecisionResultV1`] row and emits
//!    [`DecisionCompletedV1`] through `stdb-signal`. Your route handles it. With
//!    [`DecisionQueueExt::request_decision_with_retry`], a try that fails in a way that can pass is
//!    repeated. This workflow needs a `#[stdb_signal::route]` function and a `#[stdb_decision::credentials]` function
//!    in the module, which is why it is opt-in. The credentials function is how the scheduled procedure gets the key
//!    later, since no table of the crate holds it.
//!
//! All tables are private and the crate has no views: requests and results can hold text that your
//! module built from data a client must not see. Expose what clients need through your own view.
//!
//! Procedures run on a pool of instances that is separate from the one that runs reducers, so a slow provider
//! never blocks reducers. A procedure's HTTP request has a default timeout of 30 seconds and a cap of 180 seconds
//! on any timeout it asks for. The crate sets its own per-try timeout, 10 seconds unless
//! [`DecisionCredentials::timeout`] says otherwise, so a call that is abandoned frees its instance sooner. A queued
//! request waits at least that long before it is tried again.

mod answers;
mod client;
mod credentials;
#[cfg(feature = "queue")]
mod hook;
mod jev;
mod openai;
mod types;

#[cfg(feature = "queue")]
mod queue;

pub use client::DecisionProcedureExt;
pub use credentials::DecisionCredentials;
#[cfg(all(feature = "queue", not(target_arch = "wasm32")))]
pub use hook::set_native_credentials;
#[cfg(feature = "queue")]
pub use hook::{CredentialsHook, DecisionKeyQuery};
#[cfg(feature = "queue")]
pub use queue::{
    DecisionCompletedV1, DecisionOutcomeV1, DecisionQueueExt, DecisionRetryV1, StdbDecisionAttemptV1, StdbDecisionRequestV1,
    StdbDecisionResultV1, stdb_decision_attempt_run_v1, stdb_decision_attempt_v1, stdb_decision_request_v1,
    stdb_decision_result_v1,
};
pub use types::{
    DecisionAnswerV1, DecisionChoiceAnswerV1, DecisionChoiceProbabilityV1, DecisionChoiceV1, DecisionLevelV1,
    DecisionPredicateAnswerV1, DecisionProviderV1, DecisionQuestionKindV1, DecisionQuestionV1, DecisionRefusalAnswerV1,
    DecisionRequestV1, DecisionResponseV1, DecisionScoreAnswerV1, DecisionScoreProbabilityV1, DecisionUsageV1,
};

/// Registers the function below it as the source of API keys for queued requests. Put it on exactly one function,
/// in the crate that builds the module, the way `#[reducer]` marks a reducer.
///
/// The function must have the shape of [`CredentialsHook`]:
/// `fn(&ReducerContext, &DecisionKeyQuery) -> DbResult<DecisionCredentials>`. It cannot be `async`, generic or a
/// method. A missing function is a link error, not a runtime surprise.
///
/// [`DecisionQueueExt::request_decision`] calls it when the request is queued, so a missing key fails in the
/// caller's reducer, and the scheduled procedure calls it again before every try, inside a transaction. The function
/// only reads: it can look at `ctx.env` and at the module's own tables, and a write there would be committed. The
/// key is never written to a table of the crate.
///
/// In a scheduled try `ctx.sender()` is the module, so use [`DecisionKeyQuery::requester`] to know who asked.
///
/// The expansion names `::stdb_decision`, so depend on the crate under its own name.
///
/// ```
/// use spacetimedb::ReducerContext;
/// use stdb_decision::{DecisionCredentials, DecisionKeyQuery};
/// use stdb_error::DbResult;
///
/// #[stdb_decision::credentials]
/// fn keys(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
///     let _ = (ctx, query);
///     DecisionCredentials::new("sk-example")
/// }
/// ```
///
/// A wrong signature is a compile error on the offending part:
///
/// ```compile_fail
/// use spacetimedb::ReducerContext;
/// use stdb_decision::DecisionCredentials;
/// use stdb_error::DbResult;
///
/// #[stdb_decision::credentials]
/// fn keys(ctx: &ReducerContext) -> DbResult<DecisionCredentials> {
///     DecisionCredentials::new("sk-example")
/// }
/// ```
///
/// Native builds (`cargo test`) have no module linker, so tests call [`set_native_credentials`] with the function.
#[cfg(feature = "queue")]
#[doc(inline)]
pub use stdb_macros::credentials;

#[cfg(feature = "queue")]
#[doc(hidden)]
pub mod __private {
    pub use spacetimedb::ReducerContext;
    pub use stdb_error::DbResult;
}
