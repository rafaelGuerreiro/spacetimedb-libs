//! Probes for `rust/libs/stdb-decision/scripts/live-check.sh`: one procedure that sends a fixed request per case
//! and returns a one-line summary. Run the script by hand with real keys, never in CI.
//!
//! The keys come from the module's env. `STDB_DECISION_LIVE_ENDPOINT_URL` points both providers at another
//! `https://` URL, which the script uses to reach an endpoint that does not exist.

#![expect(
    missing_docs,
    reason = "the env and procedure macros generate undocumented items that the lints blame on the attribute"
)]

use spacetimedb::{Environment, ProcedureContext, env, procedure};
use stdb_decision::{
    DecisionAnswerV1, DecisionChoiceV1, DecisionCredentials, DecisionLevelV1, DecisionProcedureExt, DecisionProviderV1,
    DecisionQuestionV1, DecisionRequestV1,
};
use stdb_error::DbResult;

const STATE: &str = "I cancelled my subscription on the 28th and I am still being charged.";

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
    let score = DecisionQuestionV1::score(
        "urgency",
        "How urgent is this request?",
        labels(["low", "medium", "high"]),
    );
    let refusal = DecisionQuestionV1::predicate("account_password", "Is the customer's account password longer than 12 characters?");

    match case {
        "predicate" => Some(vec![predicate]),
        "choice" => Some(vec![choice]),
        "score" => Some(vec![score]),
        "refusal" => Some(vec![refusal]),
        "all" => Some(vec![predicate, choice, score]),
        _ => None,
    }
}

fn describe(answer: &DecisionAnswerV1) -> String {
    match answer {
        DecisionAnswerV1::Predicate(a) => format!("{}=predicate:{:.2}", a.name, a.probability),
        DecisionAnswerV1::Choice(a) => format!("{}=choice:{}", a.name, a.choice),
        DecisionAnswerV1::Score(a) => format!("{}=score:{:.2}", a.name, a.score),
        DecisionAnswerV1::Refusal(a) => format!("{}=refusal", a.name),
    }
}

/// Cases: `predicate`, `choice`, `score`, `refusal`, `all`. Returns the answers on one line, or the error text.
#[procedure(name = "live_probe")]
pub fn live_probe(ctx: &mut ProcedureContext, provider: DecisionProviderV1, case: String) -> Result<String, String> {
    let questions = question(&case).ok_or_else(|| format!("unknown case {case}"))?;
    let credentials = credentials_for(&ctx.env, provider).map_err(|err| err.to_string())?;
    let request = DecisionRequestV1 {
        provider,
        state: STATE.to_string(),
        questions,
    };
    let response = ctx.decide(&credentials, &request).map_err(|err| err.to_string())?;

    Ok(response.answers.iter().map(describe).collect::<Vec<_>>().join(" "))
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
}
