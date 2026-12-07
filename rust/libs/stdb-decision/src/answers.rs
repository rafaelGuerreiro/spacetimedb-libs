use crate::{DecisionAnswerV1, DecisionChoiceV1, DecisionProviderV1, DecisionQuestionKindV1, DecisionQuestionV1};
use stdb_error::{DbError, DbResult};

/// Checks one provider answer against the question that was sent, and replaces every option value and level label in
/// it with the question's own text. Both providers go through it, so a malformed or mismatched answer is an error
/// here, and no text the provider chose reaches the caller's tables.
pub(crate) fn check_answer(
    provider: DecisionProviderV1,
    question: &DecisionQuestionV1,
    answer: &mut DecisionAnswerV1,
) -> DbResult<()> {
    let name = &question.name;
    let label = provider.label();

    match (&question.kind, answer) {
        (_, DecisionAnswerV1::Refusal(_)) => Ok(()),
        (DecisionQuestionKindV1::Predicate, DecisionAnswerV1::Predicate(answer)) => {
            check_probability(label, name, answer.probability)
        },
        (DecisionQuestionKindV1::Choice(choices), DecisionAnswerV1::Choice(answer)) => {
            let Some(selected) = offered(choices, &answer.choice) else {
                return Err(invalid(label, name, "selected an option that was not offered".to_string()));
            };
            answer.choice = selected;
            check_optional_probability(label, name, answer.confidence)?;
            for entry in &mut answer.probabilities {
                let Some(value) = offered(choices, &entry.value) else {
                    return Err(invalid(
                        label,
                        name,
                        "reported a probability for an option that was not offered".to_string(),
                    ));
                };
                entry.value = value;
                check_probability(label, name, entry.probability)?;
            }
            Ok(())
        },
        (DecisionQuestionKindV1::Score(levels), DecisionAnswerV1::Score(answer)) => {
            check_optional_probability(label, name, answer.confidence)?;
            for entry in &mut answer.probabilities {
                let Some(level) = usize::try_from(entry.value).ok().and_then(|index| levels.get(index)) else {
                    return Err(invalid(label, name, format!("reported unknown level index {}", entry.value)));
                };
                entry.label = level.label.clone();
                check_probability(label, name, entry.probability)?;
            }
            Ok(())
        },
        (kind, answer) => Err(invalid(
            label,
            name,
            format!(
                "answered a {} question with a {} answer",
                kind_name(kind),
                answer_name(answer)
            ),
        )),
    }
}

fn offered(choices: &[DecisionChoiceV1], reported: &str) -> Option<String> {
    choices
        .iter()
        .find(|choice| choice.value == reported)
        .map(|choice| choice.value.clone())
}

fn check_optional_probability(label: &str, name: &str, value: Option<f64>) -> DbResult<()> {
    value.map_or(Ok(()), |value| check_probability(label, name, value))
}

fn check_probability(label: &str, name: &str, value: f64) -> DbResult<()> {
    if value.is_finite() && (0.0..=1.0).contains(&value) {
        return Ok(());
    }
    Err(invalid(label, name, format!("reported probability {value} outside 0..=1")))
}

/// Describes a malformed body without quoting it: the parser's own message can repeat provider text, which could be a
/// credential the provider echoed back.
pub(crate) fn parse_failure(label: &str, err: &serde_json::Error) -> DbError {
    let category = match err.classify() {
        serde_json::error::Category::Io => "unreadable body",
        serde_json::error::Category::Syntax => "invalid syntax",
        serde_json::error::Category::Data => "unexpected shape",
        serde_json::error::Category::Eof => "truncated body",
    };
    DbError::internal(format!(
        "failed to parse {label} response: {category} at line {} column {}",
        err.line(),
        err.column()
    ))
}

fn invalid(label: &str, name: &str, reason: String) -> DbError {
    DbError::internal(format!("{label} answer for question '{name}' is invalid: {reason}"))
}

fn kind_name(kind: &DecisionQuestionKindV1) -> &'static str {
    match kind {
        DecisionQuestionKindV1::Predicate => "predicate",
        DecisionQuestionKindV1::Choice(_) => "choice",
        DecisionQuestionKindV1::Score(_) => "score",
    }
}

fn answer_name(answer: &DecisionAnswerV1) -> &'static str {
    match answer {
        DecisionAnswerV1::Predicate(_) => "predicate",
        DecisionAnswerV1::Choice(_) => "choice",
        DecisionAnswerV1::Score(_) => "score",
        DecisionAnswerV1::Refusal(_) => "refusal",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DecisionChoiceAnswerV1, DecisionChoiceProbabilityV1, DecisionPredicateAnswerV1, DecisionRefusalAnswerV1,
        DecisionScoreAnswerV1, DecisionScoreProbabilityV1, types::fixtures::questions,
    };

    const PROVIDER: DecisionProviderV1 = DecisionProviderV1::Jev;

    fn predicate(probability: f64) -> DecisionAnswerV1 {
        DecisionAnswerV1::Predicate(DecisionPredicateAnswerV1 {
            name: "refund".to_string(),
            probability,
        })
    }

    fn choice(selected: &str, probability: f64) -> DecisionAnswerV1 {
        DecisionAnswerV1::Choice(DecisionChoiceAnswerV1 {
            name: "team".to_string(),
            choice: selected.to_string(),
            confidence: Some(0.9),
            probabilities: vec![DecisionChoiceProbabilityV1 {
                value: selected.to_string(),
                probability,
            }],
        })
    }

    fn score(level_index: i64) -> DecisionAnswerV1 {
        DecisionAnswerV1::Score(DecisionScoreAnswerV1 {
            name: "severity".to_string(),
            score: 1.5,
            confidence: None,
            probabilities: vec![DecisionScoreProbabilityV1 {
                label: "High".to_string(),
                value: level_index,
                probability: 0.5,
            }],
        })
    }

    fn check(question_index: usize, answer: &DecisionAnswerV1) -> DbResult<()> {
        check_answer(PROVIDER, &questions()[question_index], &mut answer.clone())
    }

    #[test]
    fn accepts_matching_answers() {
        assert!(check(0, &predicate(0.25)).is_ok());
        assert!(check(1, &choice("billing", 1.0)).is_ok());
        assert!(check(2, &score(2)).is_ok());
    }

    #[test]
    fn accepts_a_refusal_for_any_question_kind() {
        let refusal = DecisionAnswerV1::Refusal(DecisionRefusalAnswerV1 { name: "x".to_string() });

        assert!((0..3).all(|index| check(index, &refusal).is_ok()));
    }

    #[test]
    fn rejects_an_answer_of_another_kind() {
        let err = check(0, &score(0)).unwrap_err().to_string();

        assert_eq!(
            err,
            "E500: Jev answer for question 'refund' is invalid: answered a predicate question with a score answer"
        );
    }

    #[test]
    fn rejects_an_option_that_was_not_offered() {
        let err = check(1, &choice("legal", 1.0)).unwrap_err().to_string();

        assert!(err.contains("selected an option that was not offered"), "{err}");
        assert!(!err.contains("legal"), "{err}");
    }

    #[test]
    fn rejects_a_level_index_out_of_range() {
        assert!(check(2, &score(3)).unwrap_err().to_string().contains("unknown level index 3"));
        assert!(
            check(2, &score(-1))
                .unwrap_err()
                .to_string()
                .contains("unknown level index -1")
        );
    }

    #[test]
    fn rejects_probabilities_outside_zero_to_one() {
        for probability in [-0.1, 1.1, f64::NAN, f64::INFINITY] {
            let err = check(0, &predicate(probability)).unwrap_err().to_string();
            assert!(err.contains("outside 0..=1"), "{probability}: {err}");
        }
        assert!(check(1, &choice("billing", 2.0)).is_err());
    }
}
