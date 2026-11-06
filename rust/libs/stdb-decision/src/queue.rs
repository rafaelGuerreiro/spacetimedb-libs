use crate::{DecisionProcedureExt, DecisionProviderV1, DecisionRequestV1, DecisionResponseV1, token::stdb_decision_token_v1};
use spacetimedb::{
    Identity, ProcedureContext, ReducerContext, ScheduleAt, SpacetimeType, Table, Timestamp, ViewContext, procedure, table,
    view,
};
use stdb_error::{DbError, DbResult, ResultExt};
use stdb_signal::{Signal, SignalExt};
use stdb_validate::{ValidateExt, validate_str};

const MAX_TAG_LEN: u64 = 256;

/// How a queued request ended. A provider or network failure is an outcome, not a lost request.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub enum DecisionOutcomeV1 {
    Succeeded(DecisionResponseV1),
    /// The error message, including the `E###` code.
    Failed(String),
}

/// A queued request. The scheduler deletes the row when the procedure starts, so the outcome lives in
/// [`StdbDecisionResultV1`].
#[table(
    accessor = stdb_decision_request_v1,
    name = "stdb_decision_request_v1",
    private,
    scheduled(stdb_decision_request_run_v1)
)]
#[derive(Debug)]
pub struct StdbDecisionRequestV1 {
    #[primary_key]
    #[auto_inc]
    pub request_id: u64,
    pub scheduled_at: ScheduleAt,
    /// Who queued it. In the scheduled procedure, `ctx.sender()` is the module itself.
    #[index(btree)]
    pub requester: Identity,
    pub request: DecisionRequestV1,
    /// Opaque text that comes back in [`DecisionCompletedV1`], for example the id of the row you are deciding on.
    pub tag: String,
    pub created_at: Timestamp,
}

/// The outcome of one request. Delete the row once your handler has used it.
#[table(accessor = stdb_decision_result_v1, name = "stdb_decision_result_v1", private)]
#[derive(Debug)]
pub struct StdbDecisionResultV1 {
    #[primary_key]
    pub request_id: u64,
    #[index(btree)]
    pub requester: Identity,
    pub provider: DecisionProviderV1,
    pub tag: String,
    pub outcome: DecisionOutcomeV1,
    pub requested_at: Timestamp,
    pub completed_at: Timestamp,
}

/// The caller's own requests that have not started yet.
#[view(accessor = vw_stdb_decision_request_v1, name = "vw_stdb_decision_request_v1", public)]
pub fn vw_stdb_decision_request_v1(ctx: &ViewContext) -> Vec<StdbDecisionRequestV1> {
    ctx.db.stdb_decision_request_v1().requester().filter(ctx.sender()).collect()
}

/// The caller's own results.
#[view(accessor = vw_stdb_decision_result_v1, name = "vw_stdb_decision_result_v1", public)]
pub fn vw_stdb_decision_result_v1(ctx: &ViewContext) -> Vec<StdbDecisionResultV1> {
    ctx.db.stdb_decision_result_v1().requester().filter(ctx.sender()).collect()
}

/// Emitted through `stdb-signal` once the result row is saved. Handle it in your route: that handler is
/// the code that runs when the answer returns, in its own transaction, like a reducer.
#[derive(Debug, Clone)]
pub struct DecisionCompletedV1 {
    pub request_id: u64,
    pub requester: Identity,
    pub tag: String,
    pub outcome: DecisionOutcomeV1,
}
impl Signal for DecisionCompletedV1 {}

/// Workflow 2: queue a request from any reducer. A scheduled procedure calls the provider, saves the
/// result and emits [`DecisionCompletedV1`].
pub trait DecisionQueueExt {
    /// Queues `request` and returns its `request_id`. The request runs after the current transaction commits,
    /// and is dropped if the transaction rolls back.
    ///
    /// Fails right away when the request is invalid or no token is registered for its provider.
    fn request_decision(&self, request: DecisionRequestV1, tag: &str) -> DbResult<u64>;
}

impl DecisionQueueExt for ReducerContext {
    fn request_decision(&self, request: DecisionRequestV1, tag: &str) -> DbResult<u64> {
        validate_queued(&request, tag)?;

        let provider = request.provider;
        if self.db.stdb_decision_token_v1().provider().find(provider).is_none() {
            return Err(DbError::internal(format!(
                "no {} token is registered; call register_decision_token first",
                provider.label()
            )));
        }

        let job = self
            .db
            .stdb_decision_request_v1()
            .try_insert(StdbDecisionRequestV1 {
                request_id: 0,
                scheduled_at: self.timestamp.into(),
                requester: self.sender(),
                request,
                tag: tag.to_string(),
                created_at: self.timestamp,
            })
            .map_internal_ctx(format!("failed to queue a {} decision request", provider.label()))?;

        log::debug!(
            "decision request queued: request_id={}, provider={}, sender={}",
            job.request_id,
            provider.label(),
            job.requester
        );
        Ok(job.request_id)
    }
}

fn validate_queued(request: &DecisionRequestV1, tag: &str) -> DbResult<()> {
    request.validate()?;
    validate_str("tag", tag, 0, MAX_TAG_LEN)
}

#[procedure(name = "stdb_decision_request_run_v1")]
pub fn stdb_decision_request_run_v1(ctx: &mut ProcedureContext, job: StdbDecisionRequestV1) {
    // Nobody reads a scheduled procedure's return value, so a failure is raised as a panic to reach the module log.
    if let Err(err) = run(ctx, job) {
        panic!("decision request failed to complete: {err}");
    }
}

fn run(ctx: &mut ProcedureContext, job: StdbDecisionRequestV1) -> DbResult<()> {
    ctx.require_private_access()?;

    let outcome = match ctx.decide(&job.request) {
        Ok(response) => DecisionOutcomeV1::Succeeded(response),
        Err(err) => {
            log::warn!(
                "decision request failed: request_id={}, provider={}, error={err}",
                job.request_id,
                job.request.provider.label()
            );
            DecisionOutcomeV1::Failed(err.to_string())
        },
    };

    save_result(ctx, &job, &outcome)?;
    notify(ctx, &job, outcome)
}

// The result is saved in its own transaction, before the handler runs, so a failing handler can't lose it.
fn save_result(ctx: &mut ProcedureContext, job: &StdbDecisionRequestV1, outcome: &DecisionOutcomeV1) -> DbResult<()> {
    let completed_at = ctx.timestamp;
    ctx.try_with_tx(|tx| {
        tx.db
            .stdb_decision_result_v1()
            .try_insert(StdbDecisionResultV1 {
                request_id: job.request_id,
                requester: job.requester,
                provider: job.request.provider,
                tag: job.tag.clone(),
                outcome: outcome.clone(),
                requested_at: job.created_at,
                completed_at,
            })
            .map(|_| ())
            .map_internal_ctx(format!("failed to save the result of decision request {}", job.request_id))
    })
}

fn notify(ctx: &mut ProcedureContext, job: &StdbDecisionRequestV1, outcome: DecisionOutcomeV1) -> DbResult<()> {
    ctx.try_with_tx(|tx| {
        tx.emit(DecisionCompletedV1 {
            request_id: job.request_id,
            requester: job.requester,
            tag: job.tag.clone(),
            outcome: outcome.clone(),
        })
    })
    .map_internal_ctx(format!("the handler of decision request {} failed", job.request_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::fixtures::request;

    #[test]
    fn accepts_a_valid_request_with_an_empty_tag() {
        assert!(validate_queued(&request(DecisionProviderV1::Jev), "").is_ok());
    }

    #[test]
    fn rejects_a_tag_that_is_too_long() {
        let tag = "t".repeat(257);

        let err = validate_queued(&request(DecisionProviderV1::Jev), &tag)
            .unwrap_err()
            .to_string();

        assert_eq!(err, "E418: Field 'tag' must be at most 256");
    }

    #[test]
    fn rejects_an_invalid_request_before_checking_the_tag() {
        let mut invalid = request(DecisionProviderV1::OpenAi);
        invalid.questions.clear();

        let err = validate_queued(&invalid, "ok").unwrap_err().to_string();

        assert!(err.contains("Field 'questions'"), "{err}");
    }
}
