//! Wire format of the OpenAI Decisions API: questions are an array, and answers come back as an
//! array in the same order.

use crate::{
    DecisionAnswerV1, DecisionChoiceAnswerV1, DecisionChoiceProbabilityV1, DecisionPredicateAnswerV1, DecisionProviderV1,
    DecisionQuestionKindV1, DecisionQuestionV1, DecisionRefusalAnswerV1, DecisionRequestV1, DecisionResponseV1,
    DecisionScoreAnswerV1, DecisionScoreProbabilityV1, DecisionUsageV1,
    answers::{check_answer, parse_failure},
};
use serde::{Deserialize, Serialize};
use stdb_error::{DbError, DbResult, ResultExt};

const PROVIDER: DecisionProviderV1 = DecisionProviderV1::OpenAi;

#[derive(Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    input: &'a str,
    questions: Vec<WireQuestion<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum WireQuestion<'a> {
    Predicate {
        name: &'a str,
        instructions: &'a str,
    },
    Choice {
        name: &'a str,
        instructions: &'a str,
        choices: Vec<WireChoice<'a>>,
    },
    Score {
        name: &'a str,
        instructions: &'a str,
        levels: Vec<WireLevel<'a>>,
    },
}

#[derive(Serialize)]
struct WireChoice<'a> {
    value: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
}

#[derive(Serialize)]
struct WireLevel<'a> {
    label: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
}

pub(crate) fn build_body(model: &str, request: &DecisionRequestV1) -> DbResult<String> {
    let body = WireRequest {
        model,
        input: &request.state,
        questions: request.questions.iter().map(wire_question).collect(),
    };
    serde_json::to_string(&body).map_internal_ctx("failed to encode OpenAI request")
}

fn wire_question(question: &DecisionQuestionV1) -> WireQuestion<'_> {
    let name = question.name.as_str();
    let instructions = question.instructions.as_str();
    match &question.kind {
        DecisionQuestionKindV1::Predicate => WireQuestion::Predicate { name, instructions },
        DecisionQuestionKindV1::Choice(choices) => WireQuestion::Choice {
            name,
            instructions,
            choices: choices
                .iter()
                .map(|choice| WireChoice {
                    value: &choice.value,
                    description: choice.description.as_deref(),
                })
                .collect(),
        },
        DecisionQuestionKindV1::Score(levels) => WireQuestion::Score {
            name,
            instructions,
            levels: levels
                .iter()
                .map(|level| WireLevel {
                    label: &level.label,
                    description: level.description.as_deref(),
                })
                .collect(),
        },
    }
}

#[derive(Deserialize)]
struct WireResponse {
    answers: Vec<WireAnswer>,
    usage: WireUsage,
}

#[derive(Deserialize)]
struct WireUsage {
    input_tokens: u64,
    output_tokens: u64,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum WireAnswer {
    Predicate {
        name: Option<String>,
        probability: f64,
    },
    Choice {
        name: Option<String>,
        choice: String,
        confidence: Option<f64>,
        #[serde(default)]
        probabilities: Vec<WireChoiceProbability>,
    },
    Score {
        name: Option<String>,
        score: f64,
        confidence: Option<f64>,
        #[serde(default)]
        probabilities: Vec<WireScoreProbability>,
    },
    Refusal {
        name: Option<String>,
    },
}

#[derive(Deserialize)]
struct WireChoiceProbability {
    value: String,
    probability: f64,
}

#[derive(Deserialize)]
struct WireScoreProbability {
    label: String,
    value: i64,
    probability: f64,
}

impl WireAnswer {
    fn name(&self) -> Option<&str> {
        match self {
            Self::Predicate { name, .. } | Self::Choice { name, .. } | Self::Score { name, .. } | Self::Refusal { name } => {
                name.as_deref()
            },
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            Self::Predicate { .. } => "predicate",
            Self::Choice { .. } => "choice",
            Self::Score { .. } => "score",
            Self::Refusal { .. } => "refusal",
        }
    }
}

/// Turns the response body into answers. The provider answers by position, so the count has to match.
pub(crate) fn parse_response(model: &str, questions: &[DecisionQuestionV1], body: &[u8]) -> DbResult<DecisionResponseV1> {
    let response: WireResponse = serde_json::from_slice(body).map_err(|err| parse_failure("OpenAI", &err))?;

    if response.answers.len() != questions.len() {
        return Err(DbError::internal(format!(
            "OpenAI response has {} answers for {} questions",
            response.answers.len(),
            questions.len()
        )));
    }

    let mut answers = Vec::with_capacity(questions.len());
    for (question, wire) in questions.iter().zip(response.answers) {
        if let Some(reported) = wire.name()
            && reported != question.name
        {
            return Err(DbError::internal(format!(
                "OpenAI answered question '{}' where another question was expected",
                question.name
            )));
        }
        let mut answer = convert_answer(question, wire)?;
        check_answer(PROVIDER, question, &mut answer)?;
        answers.push(answer);
    }

    Ok(DecisionResponseV1 {
        model: model.to_string(),
        answers,
        usage: DecisionUsageV1 {
            input_tokens: response.usage.input_tokens,
            output_tokens: response.usage.output_tokens,
        },
    })
}

fn convert_answer(question: &DecisionQuestionV1, wire: WireAnswer) -> DbResult<DecisionAnswerV1> {
    // The name was sent with the question and checked against the response, so the question owns it.
    let name = question.name.clone();
    match (&question.kind, wire) {
        (_, WireAnswer::Refusal { .. }) => Ok(DecisionAnswerV1::Refusal(DecisionRefusalAnswerV1 { name })),
        (DecisionQuestionKindV1::Predicate, WireAnswer::Predicate { probability, .. }) => {
            Ok(DecisionAnswerV1::Predicate(DecisionPredicateAnswerV1 { name, probability }))
        },
        (
            DecisionQuestionKindV1::Choice(_),
            WireAnswer::Choice {
                choice,
                confidence,
                probabilities,
                ..
            },
        ) => Ok(DecisionAnswerV1::Choice(DecisionChoiceAnswerV1 {
            name,
            choice,
            confidence,
            probabilities: probabilities
                .into_iter()
                .map(|entry| DecisionChoiceProbabilityV1 {
                    value: entry.value,
                    probability: entry.probability,
                })
                .collect(),
        })),
        (
            DecisionQuestionKindV1::Score(_),
            WireAnswer::Score {
                score,
                confidence,
                probabilities,
                ..
            },
        ) => Ok(DecisionAnswerV1::Score(DecisionScoreAnswerV1 {
            name,
            score,
            confidence,
            probabilities: probabilities
                .into_iter()
                .map(|entry| DecisionScoreProbabilityV1 {
                    label: entry.label,
                    value: entry.value,
                    probability: entry.probability,
                })
                .collect(),
        })),
        (_, other) => Err(DbError::internal(format!(
            "OpenAI answered question '{name}' with a '{}' answer that does not match the question",
            other.type_name()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::fixtures::{questions, request};
    use serde_json::{Value, json};

    fn parse(body: Value) -> DbResult<DecisionResponseV1> {
        parse_response("gpt-6-luna", &questions(), body.to_string().as_bytes())
    }

    fn response(answers: Value) -> Value {
        json!({
            "model": "gpt-6-luna",
            "answers": answers,
            "usage": {"input_tokens": 90, "output_tokens": 0, "total_tokens": 90}
        })
    }

    fn full_answers() -> Value {
        json!([
            {"type": "predicate", "name": "refund", "probability": 0.82},
            {"type": "choice", "name": "team", "choice": "billing", "confidence": 0.9,
             "probabilities": [{"value": "billing", "probability": 0.9}, {"value": "technical", "probability": 0.1}]},
            {"type": "score", "name": "severity", "score": 1.4, "confidence": 0.7,
             "probabilities": [{"label": "Low", "value": 0, "probability": 0.1},
                               {"label": "High", "value": 1, "probability": 0.6},
                               {"label": "Critical", "value": 2, "probability": 0.3}]}
        ])
    }

    #[test]
    fn builds_the_request_with_questions_in_order() {
        let body: Value =
            serde_json::from_str(&build_body("gpt-6-luna", &request(DecisionProviderV1::OpenAi)).unwrap()).unwrap();

        assert_eq!(
            body,
            json!({
                "model": "gpt-6-luna",
                "input": "Payments failing for 3 days",
                "questions": [
                    {"type": "predicate", "name": "refund", "instructions": "Does the customer need a refund?"},
                    {
                        "type": "choice",
                        "name": "team",
                        "instructions": "Which team handles this?",
                        "choices": [{"value": "billing", "description": "Payments"}, {"value": "technical"}]
                    },
                    {
                        "type": "score",
                        "name": "severity",
                        "instructions": "How severe is the incident?",
                        "levels": [{"label": "Low", "description": "Minor"}, {"label": "High"}, {"label": "Critical"}]
                    }
                ]
            })
        );
    }

    #[test]
    fn parses_answers_and_usage() {
        let parsed = parse(response(full_answers())).unwrap();

        assert_eq!(parsed.model, "gpt-6-luna");
        assert_eq!(
            parsed.usage,
            DecisionUsageV1 {
                input_tokens: 90,
                output_tokens: 0
            }
        );
        let [
            DecisionAnswerV1::Predicate(refund),
            DecisionAnswerV1::Choice(team),
            DecisionAnswerV1::Score(severity),
        ] = parsed.answers.as_slice()
        else {
            panic!("unexpected answers: {:?}", parsed.answers);
        };
        assert_eq!(refund.probability, 0.82);
        assert_eq!((team.choice.as_str(), team.confidence), ("billing", Some(0.9)));
        assert_eq!(severity.probabilities.len(), 3);
        assert_eq!(severity.probabilities[1].label, "High");
    }

    #[test]
    fn takes_the_name_from_the_question_when_the_answer_has_none() {
        let mut answers = full_answers();
        answers[0]["name"] = Value::Null;

        let parsed = parse(response(answers)).unwrap();

        assert!(matches!(&parsed.answers[0], DecisionAnswerV1::Predicate(answer) if answer.name == "refund"));
    }

    #[test]
    fn accepts_a_choice_without_confidence_or_probabilities() {
        let mut answers = full_answers();
        answers[1] = json!({"type": "choice", "name": "team", "choice": "technical"});

        let parsed = parse(response(answers)).unwrap();

        let DecisionAnswerV1::Choice(team) = &parsed.answers[1] else {
            panic!("expected a choice answer");
        };
        assert_eq!((team.choice.as_str(), team.confidence), ("technical", None));
        assert!(team.probabilities.is_empty());
    }

    #[test]
    fn maps_a_refusal_and_keeps_the_other_answers() {
        let mut answers = full_answers();
        answers[2] = json!({"type": "refusal", "name": "severity"});

        let parsed = parse(response(answers)).unwrap();

        assert!(matches!(&parsed.answers[2], DecisionAnswerV1::Refusal(refusal) if refusal.name == "severity"));
        assert!(matches!(parsed.answers[1], DecisionAnswerV1::Choice(_)));
    }

    #[test]
    fn rejects_a_different_number_of_answers() {
        let mut answers = full_answers();
        answers.as_array_mut().unwrap().pop();

        let err = parse(response(answers)).unwrap_err().to_string();

        assert_eq!(err, "E500: OpenAI response has 2 answers for 3 questions");
    }

    #[test]
    fn rejects_an_answer_with_another_questions_name() {
        let mut answers = full_answers();
        answers[1]["name"] = json!("severity");

        let err = parse(response(answers)).unwrap_err().to_string();

        assert_eq!(
            err,
            "E500: OpenAI answered question 'team' where another question was expected"
        );
    }

    #[test]
    fn rejects_an_answer_of_the_wrong_kind() {
        let mut answers = full_answers();
        answers[0] = json!({"type": "choice", "name": "refund", "choice": "billing", "confidence": 1.0, "probabilities": []});

        let err = parse(response(answers)).unwrap_err().to_string();

        assert!(err.contains("'choice' answer that does not match the question"), "{err}");
    }

    #[test]
    fn rejects_a_choice_that_was_not_offered() {
        let mut answers = full_answers();
        answers[1]["choice"] = json!("legal");

        let err = parse(response(answers)).unwrap_err().to_string();

        assert!(err.contains("not offered"), "{err}");
        assert!(!err.contains("legal"), "{err}");
    }

    #[test]
    fn keeps_no_text_the_provider_chose() {
        let echoed = "fake-test-key";
        let mut body = response(full_answers());
        body["model"] = json!(echoed);
        body["answers"][2]["probabilities"][1]["label"] = json!(echoed);

        let parsed = parse(body).unwrap();

        assert!(!format!("{parsed:?}").contains(echoed), "{parsed:?}");
        assert_eq!(parsed.model, "gpt-6-luna");
    }

    #[test]
    fn rejects_a_probability_for_an_option_that_was_not_offered() {
        let mut answers = full_answers();
        answers[1]["probabilities"][1]["value"] = json!("fake-test-key");

        let err = parse(response(answers)).unwrap_err().to_string();

        assert!(err.contains("probability for an option that was not offered"), "{err}");
        assert!(!err.contains("fake-test-key"), "{err}");
    }

    #[test]
    fn rejects_a_body_that_is_not_the_documented_shape() {
        let err = parse(json!({"answers": "none"})).unwrap_err().to_string();

        assert!(err.starts_with("E500: failed to parse OpenAI response: "), "{err}");
    }
}
