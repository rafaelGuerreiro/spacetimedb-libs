//! Workflow 1: a procedure that asks Jev or OpenAI and returns the answer to the caller.
//!
//! Publish it with a key in the shell, then call `triage`:
//!
//! ```text
//! STDB_DECISION_OPENAI_API_KEY=sk-... spacetime publish <db>
//! spacetime call <db> triage '{"openAi": {}}' '"I cancelled on the 28th and I am still being charged."'
//! ```

#![expect(
    missing_docs,
    reason = "the env and procedure macros generate undocumented items that the lints blame on the attribute"
)]

use spacetimedb::{Environment, ProcedureContext, SpacetimeType, env, procedure};
use stdb_decision::{
    DecisionAnswerV1, DecisionChoiceV1, DecisionCredentials, DecisionLevelV1, DecisionProcedureExt, DecisionProviderV1,
    DecisionQuestionV1, DecisionRequestV1, DecisionResponseV1,
};
use stdb_error::DbResult;
use stdb_validate::validate;

const MAX_TEXT_LEN: usize = 10_000;

/// The publish-time settings. `Option` lets the module publish without a key, and a call then fails with `E404`
/// that names the missing variable. Declare a key as a plain `String` to refuse the publish instead.
#[env]
pub struct Env {
    pub STDB_DECISION_JEV_API_KEY: Option<String>,
    pub STDB_DECISION_OPENAI_API_KEY: Option<String>,
}

fn credentials_for(env: &Environment, provider: DecisionProviderV1) -> DbResult<DecisionCredentials> {
    match provider {
        DecisionProviderV1::Jev => DecisionCredentials::require("STDB_DECISION_JEV_API_KEY", env.STDB_DECISION_JEV_API_KEY()),
        DecisionProviderV1::OpenAi => {
            DecisionCredentials::require("STDB_DECISION_OPENAI_API_KEY", env.STDB_DECISION_OPENAI_API_KEY())
        },
    }
}

#[derive(Debug, PartialEq, SpacetimeType)]
pub struct TriageV1 {
    /// Probability from 0 to 1.
    pub refund_probability: f64,
    pub team: String,
    /// Index of the urgency level, between 0 (low) and 2 (high). Can fall between two levels.
    pub urgency: f64,
}

// Every caller spends the module's API budget. Add authentication and a rate limit before you publish this.
#[procedure(name = "triage")]
pub fn triage(ctx: &mut ProcedureContext, provider: DecisionProviderV1, text: String) -> Result<TriageV1, String> {
    validate()
        .string()
        .name("text")
        .range(1..=MAX_TEXT_LEN)
        .max_bytes(MAX_TEXT_LEN)
        .validate(&text)
        .map_err(|err| err.to_string())?;

    let credentials = credentials_for(&ctx.env, provider).map_err(|err| err.to_string())?;
    let response = ctx
        .decide(&credentials, &triage_request(provider, text))
        .map_err(|err| err.to_string())?;
    triage_from(&response)
}

fn triage_request(provider: DecisionProviderV1, text: String) -> DecisionRequestV1 {
    let choice = |value: &str, description: &str| DecisionChoiceV1 {
        value: value.to_string(),
        description: Some(description.to_string()),
    };
    let level = |label: &str| DecisionLevelV1 {
        label: label.to_string(),
        description: None,
    };

    DecisionRequestV1 {
        provider,
        state: text,
        questions: vec![
            DecisionQuestionV1::predicate("refund_needed", "Does this customer need a refund?"),
            DecisionQuestionV1::choice(
                "team",
                "Which team should handle this request?",
                vec![
                    choice("billing", "Payments and charges"),
                    choice("technical", "Something is broken"),
                    choice("account", "Login and profile"),
                ],
            ),
            DecisionQuestionV1::score(
                "urgency",
                "How urgent is this request?",
                vec![level("low"), level("medium"), level("high")],
            ),
        ],
    }
}

/// Answers come back in question order, and each one has the kind of its question or is a refusal.
fn triage_from(response: &DecisionResponseV1) -> Result<TriageV1, String> {
    let [
        DecisionAnswerV1::Predicate(refund),
        DecisionAnswerV1::Choice(team),
        DecisionAnswerV1::Score(urgency),
    ] = response.answers.as_slice()
    else {
        return Err("the provider refused at least one question".to_string());
    };

    Ok(TriageV1 {
        refund_probability: refund.probability,
        team: team.choice.clone(),
        urgency: urgency.score,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use stdb_decision::{
        DecisionChoiceAnswerV1, DecisionPredicateAnswerV1, DecisionRefusalAnswerV1, DecisionScoreAnswerV1, DecisionUsageV1,
    };

    fn response(answers: Vec<DecisionAnswerV1>) -> DecisionResponseV1 {
        DecisionResponseV1 {
            model: "test".to_string(),
            answers,
            usage: DecisionUsageV1 {
                input_tokens: 1,
                output_tokens: 0,
            },
        }
    }

    fn answers() -> Vec<DecisionAnswerV1> {
        vec![
            DecisionAnswerV1::Predicate(DecisionPredicateAnswerV1 {
                name: "refund_needed".to_string(),
                probability: 0.9,
            }),
            DecisionAnswerV1::Choice(DecisionChoiceAnswerV1 {
                name: "team".to_string(),
                choice: "billing".to_string(),
                confidence: Some(0.8),
                probabilities: vec![],
            }),
            DecisionAnswerV1::Score(DecisionScoreAnswerV1 {
                name: "urgency".to_string(),
                score: 1.5,
                confidence: None,
                probabilities: vec![],
            }),
        ]
    }

    #[test]
    fn the_request_is_valid_for_both_providers() {
        for provider in [DecisionProviderV1::Jev, DecisionProviderV1::OpenAi] {
            assert!(triage_request(provider, "text".to_string()).validate().is_ok());
        }
    }

    #[test]
    fn maps_the_three_answers_into_a_triage() {
        let triage = triage_from(&response(answers())).unwrap();

        assert_eq!(
            triage,
            TriageV1 {
                refund_probability: 0.9,
                team: "billing".to_string(),
                urgency: 1.5
            }
        );
    }

    #[test]
    fn a_refused_question_is_an_error() {
        let mut answers = answers();
        answers[1] = DecisionAnswerV1::Refusal(DecisionRefusalAnswerV1 {
            name: "team".to_string(),
        });

        let err = triage_from(&response(answers)).unwrap_err();

        assert_eq!(err, "the provider refused at least one question");
    }
}
