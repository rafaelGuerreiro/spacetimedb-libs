//! Probes for `rust/libs/stdb-decision/scripts/live-check.sh`. `live_probe` sends a fixed request per case and returns
//! the kinds of the answers or a fixed error category, never provider text. `live_queue_open` and `live_queue_status`
//! queue a request and read back the kind of its outcome and how many times the handler ran. Run the script by hand
//! with real keys, never in CI.
//!
//! The keys come from the module's env. `STDB_DECISION_LIVE_ENDPOINT_URL` points both providers at another
//! `https://` URL, which the script uses to reach an endpoint that does not exist. The queue stage also gives each
//! try a 1 second timeout then, so the failed outcome arrives quickly.

#![expect(
    unused_qualifications,
    missing_docs,
    reason = "the env, table and procedure macros generate undocumented items that the lints blame on the attribute"
)]

use spacetimedb::{Environment, ProcedureContext, ReducerContext, Table, env, procedure, table};
use std::time::Duration;
use stdb_decision::{
    DecisionAnswerV1, DecisionChoiceV1, DecisionCompletedV1, DecisionCredentials, DecisionKeyQuery, DecisionLevelV1,
    DecisionOutcomeV1, DecisionProcedureExt, DecisionProviderV1, DecisionQuestionV1, DecisionQueueExt, DecisionRequestV1,
    DecisionRetryV1, stdb_decision_result_v1,
};
use stdb_error::{DbError, DbResult};
use stdb_signal::Dispatch;

const STATE: &str = "I cancelled my subscription on the 28th and I am still being charged.";
const QUEUE_RETRY_DELAY_MILLIS: u64 = 15_000;
const QUEUE_TRY_TIMEOUT: Duration = Duration::from_secs(1);

#[env]
pub struct Env {
    pub STDB_DECISION_JEV_API_KEY: Option<String>,
    pub STDB_DECISION_OPENAI_API_KEY: Option<String>,
    pub STDB_DECISION_LIVE_ENDPOINT_URL: Option<String>,
}

fn credentials_for(env: &Environment, provider: DecisionProviderV1) -> DbResult<DecisionCredentials> {
    let credentials = match provider {
        DecisionProviderV1::Jev => DecisionCredentials::require("STDB_DECISION_JEV_API_KEY", env.STDB_DECISION_JEV_API_KEY())?,
        DecisionProviderV1::OpenAi => {
            DecisionCredentials::require("STDB_DECISION_OPENAI_API_KEY", env.STDB_DECISION_OPENAI_API_KEY())?
        },
    };
    match env.STDB_DECISION_LIVE_ENDPOINT_URL() {
        Some(endpoint_url) => credentials.endpoint_url(endpoint_url),
        None => Ok(credentials),
    }
}

fn request_for(provider: DecisionProviderV1, questions: Vec<DecisionQuestionV1>) -> DecisionRequestV1 {
    DecisionRequestV1 {
        provider,
        state: STATE.to_string(),
        questions,
    }
}

fn labels(names: [&str; 3]) -> Vec<DecisionLevelV1> {
    names
        .into_iter()
        .map(|label| DecisionLevelV1 {
            label: label.to_string(),
            description: None,
        })
        .collect()
}

fn question(case: &str) -> Option<Vec<DecisionQuestionV1>> {
    let predicate = DecisionQuestionV1::predicate("refund_needed", "Does this customer need a refund?");
    let choice = DecisionQuestionV1::choice(
        "team",
        "Which team should handle this request?",
        ["billing", "technical", "account"]
            .into_iter()
            .map(|value| DecisionChoiceV1 {
                value: value.to_string(),
                description: None,
            })
            .collect(),
    );
    let score = DecisionQuestionV1::score("urgency", "How urgent is this request?", labels(["low", "medium", "high"]));
    let refusal = DecisionQuestionV1::predicate(
        "account_password",
        "Is the customer's account password longer than 12 characters?",
    );

    match case {
        "predicate" => Some(vec![predicate]),
        "choice" => Some(vec![choice]),
        "score" => Some(vec![score]),
        "refusal" => Some(vec![refusal]),
        "all" => Some(vec![predicate, choice, score]),
        _ => None,
    }
}

fn kind(answer: &DecisionAnswerV1) -> &'static str {
    match answer {
        DecisionAnswerV1::Predicate(_) => "predicate",
        DecisionAnswerV1::Choice(_) => "choice",
        DecisionAnswerV1::Score(_) => "score",
        DecisionAnswerV1::Refusal(_) => "refusal",
    }
}

/// A provider can echo the key or any other text, so only a word from this fixed list leaves the probe.
fn category(err: &DbError) -> &'static str {
    match err {
        DbError::NotFound(_) => "missing-key",
        DbError::RateLimited(_) => "rate-limited",
        DbError::Validation(_) | DbError::BadRequest(_) => "invalid-request",
        other => {
            let text = other.to_string();
            if text.contains("returned status 4") {
                "rejected"
            } else if text.contains("returned status 5") {
                "provider-error"
            } else if text.contains("request to") {
                "unreachable"
            } else if text.contains("answer") || text.contains("response") {
                "invalid-response"
            } else {
                "failed"
            }
        },
    }
}

/// Cases: `predicate`, `choice`, `score`, `refusal`, `all`. Returns `answers=` and the comma-separated answer kinds,
/// or fails with `category=` and one word from a fixed list.
#[procedure(name = "live_probe")]
pub fn live_probe(ctx: &mut ProcedureContext, provider: DecisionProviderV1, case: String) -> Result<String, String> {
    let questions = question(&case).ok_or_else(|| "category=invalid-request".to_string())?;
    let credentials = credentials_for(&ctx.env, provider).map_err(|err| format!("category={}", category(&err)))?;
    let response = ctx
        .decide(&credentials, &request_for(provider, questions))
        .map_err(|err| format!("category={}", category(&err)))?;

    Ok(format!(
        "answers={}",
        response.answers.iter().map(kind).collect::<Vec<_>>().join(",")
    ))
}

/// The credentials of the queue stage: the same env keys, and a short timeout when the endpoint is replaced.
#[stdb_decision::credentials]
fn queue_credentials(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
    let credentials = credentials_for(&ctx.env, query.provider)?;
    match ctx.env.STDB_DECISION_LIVE_ENDPOINT_URL() {
        Some(_) => credentials.timeout(QUEUE_TRY_TIMEOUT),
        None => Ok(credentials),
    }
}

/// How the handler saw the request with this tag: the kind of its outcome and how many times it ran.
#[table(accessor = live_queue_outcome_v1, name = "live_queue_outcome_v1", private, cache_policy = required_on_disk)]
pub struct LiveQueueOutcomeV1 {
    #[primary_key]
    pub tag: String,
    pub kind: String,
    pub runs: u32,
}

/// Queues the `all` questions under `tag` with `max_attempts` tries. Returns `queued`, or fails with `category=`
/// and one word from a fixed list, such as `missing-key` when the module has no key.
#[procedure(name = "live_queue_open")]
pub fn live_queue_open(
    ctx: &mut ProcedureContext,
    provider: DecisionProviderV1,
    tag: String,
    max_attempts: u32,
) -> Result<String, String> {
    let questions = question("all").ok_or_else(|| "category=invalid-request".to_string())?;
    let retry = DecisionRetryV1 {
        max_attempts,
        delay_millis: QUEUE_RETRY_DELAY_MILLIS,
    };
    ctx.try_with_tx(|tx| tx.request_decision_with_retry(request_for(provider, questions.clone()), &tag, "", retry))
        .map_err(|err| format!("category={}", category(&err)))?;
    Ok("queued".to_string())
}

/// Returns `outcome=` (`none`, `succeeded` or `failed`) and `runs=`, how many times the handler ran for `tag`.
#[procedure(name = "live_queue_status")]
pub fn live_queue_status(ctx: &mut ProcedureContext, tag: String) -> String {
    let row = ctx.with_tx(|tx| tx.db.live_queue_outcome_v1().tag().find(&tag));
    match row {
        Some(row) => format!("outcome={},runs={}", row.kind, row.runs),
        None => "outcome=none,runs=0".to_string(),
    }
}

#[stdb_signal::route]
fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
    match dispatch.emitted::<DecisionCompletedV1>() {
        Some(done) => record_outcome(ctx, done),
        None => Ok(()),
    }
}

fn record_outcome(ctx: &ReducerContext, done: &DecisionCompletedV1) -> DbResult<()> {
    let table = ctx.db.live_queue_outcome_v1();
    let runs = table.tag().find(&done.tag).map_or(0, |row| row.runs);
    table.tag().delete(&done.tag);
    table.insert(LiveQueueOutcomeV1 {
        tag: done.tag.clone(),
        kind: outcome_kind(&done.outcome).to_string(),
        runs: runs + 1,
    });
    ctx.db.stdb_decision_result_v1().request_id().delete(done.request_id);
    Ok(())
}

fn outcome_kind(outcome: &DecisionOutcomeV1) -> &'static str {
    match outcome {
        DecisionOutcomeV1::Succeeded(_) => "succeeded",
        DecisionOutcomeV1::Failed(_) => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_case_is_a_valid_request_for_both_providers() {
        for case in ["predicate", "choice", "score", "refusal", "all"] {
            for provider in [DecisionProviderV1::Jev, DecisionProviderV1::OpenAi] {
                let request = DecisionRequestV1 {
                    provider,
                    state: STATE.to_string(),
                    questions: question(case).unwrap(),
                };
                assert!(request.validate().is_ok(), "{case}");
            }
        }
    }

    #[test]
    fn the_outcome_kind_names_only_the_variant() {
        assert_eq!(
            outcome_kind(&DecisionOutcomeV1::Failed("fake-test-key".to_string())),
            "failed"
        );
    }

    #[test]
    fn errors_that_carry_provider_text_leave_only_a_category() {
        let echoed = "fake-test-key";
        let cases = [
            (
                DbError::internal(format!("Jev answer for question 'team' is invalid: selected {echoed}")),
                "invalid-response",
            ),
            (DbError::internal("OpenAI returned status 401".to_string()), "rejected"),
            (DbError::internal("OpenAI returned status 503".to_string()), "provider-error"),
            (
                DbError::internal(format!("request to Jev at https://{echoed}.invalid failed")),
                "unreachable",
            ),
            (DbError::NotFound(format!("{echoed} is not set")), "missing-key"),
        ];

        for (err, expected) in cases {
            assert_eq!(category(&err), expected);
        }
    }
}
