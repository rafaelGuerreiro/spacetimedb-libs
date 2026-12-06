//! Jev and OpenAI Decisions API client for SpacetimeDB modules.
//!
//! A decision request is a piece of text (the "state") plus questions with a fixed answer shape: a
//! yes/no probability, one choice out of several, or a score on ordered levels. Both providers take
//! the same [`DecisionRequestV1`] and return the same [`DecisionResponseV1`].
//!
//! The API token for each provider lives in a private table that has no view. Register it with
//! [`DecisionTokenExt::register_decision_token`] from a reducer of your own.
//!
//! There are two ways to ask:
//!
//! 1. **Procedures**: [`DecisionProcedureExt::decide`] makes the HTTP call inside your own procedure
//!    and returns the answer.
//! 2. **Tables** (feature `queue`): [`DecisionQueueExt::request_decision`] queues the request from any
//!    reducer. A scheduled procedure makes the call, saves a [`StdbDecisionResultV1`] row and emits
//!    [`DecisionCompletedV1`] through `stdb-signal`. Your route handles it. With
//!    [`DecisionQueueExt::request_decision_with_retry`], a try that fails in a way that can pass is
//!    repeated. This workflow needs a `#[stdb_signal::route]` function in the module, which is why it is opt-in.
//!
//! All tables are private and the crate has no views: requests and results can hold text that your
//! module built from data a client must not see. Expose what clients need through your own view.
//!
//! SpacetimeDB cuts a procedure's HTTP request off at 500 ms, so a slower provider answer fails with
//! an error instead of hanging the module.

mod answers;
mod client;
mod jev;
mod openai;
mod token;
mod types;

#[cfg(feature = "queue")]
mod queue;

pub use client::DecisionProcedureExt;
#[cfg(feature = "queue")]
pub use queue::{
    DecisionCompletedV1, DecisionOutcomeV1, DecisionQueueExt, DecisionRetryV1, StdbDecisionAttemptV1, StdbDecisionRequestV1,
    StdbDecisionResultV1, stdb_decision_attempt_run_v1, stdb_decision_attempt_v1, stdb_decision_request_v1,
    stdb_decision_result_v1,
};
pub use token::{DecisionTokenExt, StdbDecisionTokenV1, stdb_decision_token_v1};
pub use types::{
    DecisionAnswerV1, DecisionChoiceAnswerV1, DecisionChoiceProbabilityV1, DecisionChoiceV1, DecisionLevelV1,
    DecisionPredicateAnswerV1, DecisionProviderV1, DecisionQuestionKindV1, DecisionQuestionV1, DecisionRefusalAnswerV1,
    DecisionRequestV1, DecisionResponseV1, DecisionScoreAnswerV1, DecisionScoreProbabilityV1, DecisionUsageV1,
};
