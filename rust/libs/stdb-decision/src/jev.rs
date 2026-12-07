//! Wire format of the Jev (TypeSafe) decisions API: questions are an object keyed by question name,
//! and answers come back as an object with the same keys.

use crate::{
    DecisionAnswerV1, DecisionChoiceAnswerV1, DecisionChoiceProbabilityV1, DecisionPredicateAnswerV1, DecisionProviderV1,
    DecisionQuestionKindV1, DecisionQuestionV1, DecisionRefusalAnswerV1, DecisionRequestV1, DecisionResponseV1,
    DecisionScoreAnswerV1, DecisionScoreProbabilityV1, DecisionUsageV1,
    answers::{check_answer, parse_failure},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use stdb_error::{DbError, DbResult, ResultExt};

const PROVIDER: DecisionProviderV1 = DecisionProviderV1::Jev;

#[derive(Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    state: &'a str,
    questions: BTreeMap<&'a str, WireQuestion<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum WireQuestion<'a> {
    /// Jev calls its yes/no question `noul`.
    Noul {
        instructions: &'a str,
    },
    Choice {
        instructions: &'a str,
        criteria: BTreeMap<&'a str, Option<&'a str>>,
    },
    Score {
        instructions: &'a str,
        criteria: Vec<String>,
    },
}

pub(crate) fn build_body(model: &str, request: &DecisionRequestV1) -> DbResult<String> {
    let questions = request
        .questions
        .iter()
        .map(|question| (question.name.as_str(), wire_question(question)))
        .collect();

    let body = WireRequest {
        model,
        state: &request.state,
        questions,
    };
    serde_json::to_string(&body).map_internal_ctx("failed to encode Jev request")
}

fn wire_question(question: &DecisionQuestionV1) -> WireQuestion<'_> {
    let instructions = question.instructions.as_str();
    match &question.kind {
        DecisionQuestionKindV1::Predicate => WireQuestion::Noul { instructions },
        DecisionQuestionKindV1::Choice(choices) => WireQuestion::Choice {
            instructions,
            criteria: choices
                .iter()
                .map(|choice| (choice.value.as_str(), choice.description.as_deref()))
                .collect(),
        },
        // Jev levels are plain strings, so the description rides along with the label.
        DecisionQuestionKindV1::Score(levels) => WireQuestion::Score {
            instructions,
            criteria: levels
                .iter()
                .map(|level| match &level.description {
                    Some(description) => format!("{}: {description}", level.label),
                    None => level.label.clone(),
                })
                .collect(),
        },
    }
}

#[derive(Deserialize)]
struct WireResponse {
    answers: HashMap<String, WireAnswer>,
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
    Noul {
        noul: f64,
    },
    Choice {
        choice: String,
        confidence: Option<f64>,
        probabilities: Option<HashMap<String, f64>>,
    },
    Score {
        score: f64,
        confidence: Option<f64>,
        /// Keyed by the zero-based level index.
        probabilities: Option<HashMap<String, f64>>,
    },
    Refusal,
}

/// Turns the response body into answers in question order.
pub(crate) fn parse_response(model: &str, questions: &[DecisionQuestionV1], body: &[u8]) -> DbResult<DecisionResponseV1> {
    let mut response: WireResponse = serde_json::from_slice(body).map_err(|err| parse_failure("Jev", &err))?;

    let mut answers = Vec::with_capacity(questions.len());
    for question in questions {
        let Some(wire) = response.answers.remove(&question.name) else {
            return Err(DbError::internal(format!(
                "Jev response has no answer for question '{}'",
                question.name
            )));
        };
        let mut answer = convert_answer(question, wire)?;
        check_answer(PROVIDER, question, &mut answer)?;
        answers.push(answer);
    }

    if !response.answers.is_empty() {
        return Err(DbError::internal(
            "Jev response has an answer for a question that was not asked".to_string(),
        ));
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
    let name = question.name.clone();
    match (&question.kind, wire) {
        (_, WireAnswer::Refusal) => Ok(DecisionAnswerV1::Refusal(DecisionRefusalAnswerV1 { name })),
        (DecisionQuestionKindV1::Predicate, WireAnswer::Noul { noul }) => {
            Ok(DecisionAnswerV1::Predicate(DecisionPredicateAnswerV1 {
                name,
                probability: noul,
            }))
        },
        (
            DecisionQuestionKindV1::Choice(choices),
            WireAnswer::Choice {
                choice,
                confidence,
                probabilities,
            },
        ) => {
            let mut reported = probabilities.unwrap_or_default();
            let probabilities: Vec<_> = choices
                .iter()
                .filter_map(|option| {
                    reported.remove(&option.value).map(|probability| DecisionChoiceProbabilityV1 {
                        value: option.value.clone(),
                        probability,
                    })
                })
                .collect();
            reject_leftovers(&name, "option", &reported)?;
            Ok(DecisionAnswerV1::Choice(DecisionChoiceAnswerV1 {
                name,
                choice,
                confidence,
                probabilities,
            }))
        },
        (
            DecisionQuestionKindV1::Score(levels),
            WireAnswer::Score {
                score,
                confidence,
                probabilities,
            },
        ) => {
            let mut reported = probabilities.unwrap_or_default();
            let probabilities: Vec<_> = levels
                .iter()
                .enumerate()
                .filter_map(|(index, level)| {
                    reported
                        .remove(&index.to_string())
                        .map(|probability| DecisionScoreProbabilityV1 {
                            label: level.label.clone(),
                            value: index as i64,
                            probability,
                        })
                })
                .collect();
            reject_leftovers(&name, "level", &reported)?;
            Ok(DecisionAnswerV1::Score(DecisionScoreAnswerV1 {
                name,
                score,
                confidence,
                probabilities,
            }))
        },
        (_, other) => Err(DbError::internal(format!(
            "Jev answered question '{name}' with a '{}' answer that does not match the question",
            wire_type(&other)
        ))),
    }
}

fn reject_leftovers(name: &str, what: &str, leftovers: &HashMap<String, f64>) -> DbResult<()> {
    if leftovers.is_empty() {
        return Ok(());
    }
    Err(DbError::internal(format!(
        "Jev answer for question '{name}' reports a probability for an unknown {what}"
    )))
}

fn wire_type(answer: &WireAnswer) -> &'static str {
    match answer {
        WireAnswer::Noul { .. } => "noul",
        WireAnswer::Choice { .. } => "choice",
        WireAnswer::Score { .. } => "score",
        WireAnswer::Refusal => "refusal",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::fixtures::{questions, request};
    use serde_json::{Value, json};

    fn body_json(request: &DecisionRequestV1) -> Value {
        serde_json::from_str(&build_body("jev-latest", request).unwrap()).unwrap()
    }

    fn parse(body: Value) -> DbResult<DecisionResponseV1> {
        parse_response("jev-latest", &questions(), body.to_string().as_bytes())
    }

    fn response(answers: Value) -> Value {
        json!({"model": "jev-1.14.0", "answers": answers, "usage": {"input_tokens": 120, "output_tokens": 4}})
    }

    fn full_answers() -> Value {
        json!({
            "refund": {"type": "noul", "noul": 0.82},
            "team": {"type": "choice", "choice": "billing", "confidence": 0.9,
                     "probabilities": {"billing": 0.9, "technical": 0.1}},
            "severity": {"type": "score", "score": 1.4, "confidence": 0.7,
                         "legend": {"0": "Low", "1": "High", "2": "Critical"},
                         "probabilities": {"0": 0.1, "1": 0.6, "2": 0.3}}
        })
    }

    #[test]
    fn builds_the_request_with_one_entry_per_question_kind() {
        let body = body_json(&request(DecisionProviderV1::Jev));

        assert_eq!(
            body,
            json!({
                "model": "jev-latest",
                "state": "Payments failing for 3 days",
                "questions": {
                    "refund": {"type": "noul", "instructions": "Does the customer need a refund?"},
                    "team": {
                        "type": "choice",
                        "instructions": "Which team handles this?",
                        "criteria": {"billing": "Payments", "technical": null}
                    },
                    "severity": {
                        "type": "score",
                        "instructions": "How severe is the incident?",
                        "criteria": ["Low: Minor", "High", "Critical"]
                    }
                }
            })
        );
    }

    #[test]
    fn parses_answers_in_question_order() {
        let parsed = parse(response(full_answers())).unwrap();

        assert_eq!(
            parsed.model, "jev-latest",
            "the model that was asked for, not the one the provider names"
        );
        assert_eq!(
            parsed.usage,
            DecisionUsageV1 {
                input_tokens: 120,
                output_tokens: 4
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
        assert_eq!((refund.name.as_str(), refund.probability), ("refund", 0.82));
        assert_eq!(team.choice, "billing");
        assert_eq!(team.confidence, Some(0.9));
        let team_probabilities: Vec<_> = team.probabilities.iter().map(|p| (p.value.as_str(), p.probability)).collect();
        assert_eq!(team_probabilities, [("billing", 0.9), ("technical", 0.1)]);
        assert_eq!(severity.score, 1.4);
        let levels: Vec<_> = severity.probabilities.iter().map(|p| (p.label.as_str(), p.value)).collect();
        assert_eq!(levels, [("Low", 0), ("High", 1), ("Critical", 2)]);
    }

    #[test]
    fn maps_a_refusal_for_one_question_and_keeps_the_others() {
        let mut answers = full_answers();
        answers["team"] = json!({"type": "refusal"});

        let parsed = parse(response(answers)).unwrap();

        assert!(matches!(&parsed.answers[1], DecisionAnswerV1::Refusal(refusal) if refusal.name == "team"));
        assert!(matches!(parsed.answers[0], DecisionAnswerV1::Predicate(_)));
    }

    #[test]
    fn accepts_a_choice_without_probabilities_or_confidence() {
        let mut answers = full_answers();
        answers["team"] = json!({"type": "choice", "choice": "technical"});

        let parsed = parse(response(answers)).unwrap();

        let DecisionAnswerV1::Choice(team) = &parsed.answers[1] else {
            panic!("expected a choice answer");
        };
        assert_eq!(team.confidence, None);
        assert!(team.probabilities.is_empty());
    }

    #[test]
    fn rejects_a_missing_answer() {
        let mut answers = full_answers();
        answers.as_object_mut().unwrap().remove("severity");

        let err = parse(response(answers)).unwrap_err().to_string();

        assert_eq!(err, "E500: Jev response has no answer for question 'severity'");
    }

    #[test]
    fn rejects_an_answer_for_an_unknown_question() {
        let mut answers = full_answers();
        answers["surprise"] = json!({"type": "noul", "noul": 0.5});

        let err = parse(response(answers)).unwrap_err().to_string();

        assert_eq!(err, "E500: Jev response has an answer for a question that was not asked");
    }

    #[test]
    fn rejects_an_answer_of_the_wrong_kind() {
        let mut answers = full_answers();
        answers["refund"] = json!({"type": "score", "score": 1.0});

        let err = parse(response(answers)).unwrap_err().to_string();

        assert!(err.contains("'score' answer that does not match the question"), "{err}");
    }

    #[test]
    fn rejects_a_probability_for_an_option_that_was_not_offered() {
        let mut answers = full_answers();
        answers["team"] = json!({"type": "choice", "choice": "billing", "probabilities": {"billing": 0.5, "legal": 0.5}});

        let err = parse(response(answers)).unwrap_err().to_string();

        assert!(err.contains("unknown option"), "{err}");
        assert!(!err.contains("legal"), "{err}");
    }

    #[test]
    fn rejects_a_body_that_is_not_the_documented_shape() {
        let err = parse(json!({"model": "jev-1.14.0"})).unwrap_err().to_string();

        assert!(err.starts_with("E500: failed to parse Jev response: "), "{err}");
    }
}
