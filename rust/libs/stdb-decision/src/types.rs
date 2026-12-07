use spacetimedb::SpacetimeType;
use std::collections::HashSet;
use stdb_error::DbResult;
use stdb_validate::validate;

// Caps match the strictest provider limit that a module can hit without extra configuration.
const MAX_STATE_LEN: usize = 1_000_000;
const MAX_QUESTIONS: usize = 400;
const MAX_NAME_LEN: usize = 64;
const MAX_INSTRUCTIONS_LEN: usize = 20_000;
const MAX_OPTION_LEN: usize = 256;
const MAX_DESCRIPTION_LEN: usize = 2_000;
const MIN_CHOICES: usize = 2;
const MAX_CHOICES: usize = 255;
const MIN_LEVELS: usize = 2;
const MAX_LEVELS: usize = 10;

/// The service that answers a decision request. Each provider has its own API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SpacetimeType)]
pub enum DecisionProviderV1 {
    /// Jev.
    Jev,
    /// OpenAI.
    OpenAi,
}

impl DecisionProviderV1 {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Jev => "Jev",
            Self::OpenAi => "OpenAI",
        }
    }

    pub(crate) fn default_endpoint_url(self) -> &'static str {
        match self {
            Self::Jev => "https://api.typesafe.ai/v1/systemone",
            Self::OpenAi => "https://api.openai.com/v1/decisions",
        }
    }

    pub(crate) fn default_model(self) -> &'static str {
        match self {
            Self::Jev => "jev-latest",
            Self::OpenAi => "gpt-6-luna",
        }
    }
}

/// One option of a choice question.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionChoiceV1 {
    /// What the model sends back when it picks this option.
    pub value: String,
    /// Helps the model tell the options apart.
    pub description: Option<String>,
}

/// One level of a score question. Levels are ordered, lowest first.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionLevelV1 {
    /// Name of the level.
    pub label: String,
    /// Helps the model tell the levels apart.
    pub description: Option<String>,
}

/// The answer shape of a question.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub enum DecisionQuestionKindV1 {
    /// A yes/no question. The answer is the probability of "yes".
    Predicate,
    /// Pick one of 2 to 255 options.
    Choice(Vec<DecisionChoiceV1>),
    /// Rate the state on 2 to 10 ordered levels.
    Score(Vec<DecisionLevelV1>),
}

/// One question about the state.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionQuestionV1 {
    /// Unique in the request. Answers are matched back to questions by this name.
    pub name: String,
    /// What to evaluate.
    pub instructions: String,
    /// The answer shape.
    pub kind: DecisionQuestionKindV1,
}

impl DecisionQuestionV1 {
    /// A yes/no question.
    pub fn predicate(name: impl Into<String>, instructions: impl Into<String>) -> Self {
        Self::new(name, instructions, DecisionQuestionKindV1::Predicate)
    }

    /// A question with one answer out of `choices`.
    pub fn choice(name: impl Into<String>, instructions: impl Into<String>, choices: Vec<DecisionChoiceV1>) -> Self {
        Self::new(name, instructions, DecisionQuestionKindV1::Choice(choices))
    }

    /// A question rated on ordered `levels`, lowest first.
    pub fn score(name: impl Into<String>, instructions: impl Into<String>, levels: Vec<DecisionLevelV1>) -> Self {
        Self::new(name, instructions, DecisionQuestionKindV1::Score(levels))
    }

    fn new(name: impl Into<String>, instructions: impl Into<String>, kind: DecisionQuestionKindV1) -> Self {
        Self {
            name: name.into(),
            instructions: instructions.into(),
            kind,
        }
    }
}

/// What to ask and who to ask. This is the argument of both workflows.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionRequestV1 {
    /// Who answers.
    pub provider: DecisionProviderV1,
    /// The content to evaluate. Plain text; send JSON as a JSON string.
    pub state: String,
    /// What to ask about the state.
    pub questions: Vec<DecisionQuestionV1>,
}

impl DecisionRequestV1 {
    /// Checks the request before any HTTP call, so a bad request fails fast.
    #[must_use = "a validation result must be checked"]
    pub fn validate(&self) -> DbResult<()> {
        validate_text("state", &self.state, 1, MAX_STATE_LEN)?;
        validate_count("questions", self.questions.len(), 1, MAX_QUESTIONS)?;

        let mut names = HashSet::new();
        for (index, question) in self.questions.iter().enumerate() {
            validate_question(index, question)?;
            if !names.insert(question.name.as_str()) {
                return Err(stdb_validate::ValidationError::field_duplicated(format!(
                    "questions[{index}].name"
                )));
            }
        }
        Ok(())
    }
}

pub(crate) fn validate_text(name: &str, value: &str, min: usize, max: usize) -> DbResult<()> {
    validate()
        .string()
        .name(name)
        .range(min..=max)
        .max_bytes(max)
        .validate(value)?;
    Ok(())
}

fn validate_count(name: &str, value: usize, min: usize, max: usize) -> DbResult<()> {
    validate().number().name(name).range(min..=max).validate(value)?;
    Ok(())
}

fn validate_question(index: usize, question: &DecisionQuestionV1) -> DbResult<()> {
    validate_text(&format!("questions[{index}].name"), &question.name, 1, MAX_NAME_LEN)?;
    validate_text(
        &format!("questions[{index}].instructions"),
        &question.instructions,
        1,
        MAX_INSTRUCTIONS_LEN,
    )?;

    match &question.kind {
        DecisionQuestionKindV1::Predicate => Ok(()),
        DecisionQuestionKindV1::Choice(choices) => {
            validate_count(
                &format!("questions[{index}].choices"),
                choices.len(),
                MIN_CHOICES,
                MAX_CHOICES,
            )?;
            let entries = choices.iter().map(|choice| (&choice.value, &choice.description));
            validate_options(index, "choices", "value", entries)
        },
        DecisionQuestionKindV1::Score(levels) => {
            validate_count(&format!("questions[{index}].levels"), levels.len(), MIN_LEVELS, MAX_LEVELS)?;
            let entries = levels.iter().map(|level| (&level.label, &level.description));
            validate_options(index, "levels", "label", entries)
        },
    }
}

fn validate_options<'a>(
    index: usize,
    list: &str,
    key: &str,
    entries: impl Iterator<Item = (&'a String, &'a Option<String>)>,
) -> DbResult<()> {
    let mut seen = HashSet::new();
    for (position, (value, description)) in entries.enumerate() {
        let field = format!("questions[{index}].{list}[{position}]");
        validate_text(&format!("{field}.{key}"), value, 1, MAX_OPTION_LEN)?;
        if let Some(description) = description {
            validate_text(&format!("{field}.description"), description, 0, MAX_DESCRIPTION_LEN)?;
        }
        // Answers refer to options by this key, so a duplicate would make them ambiguous.
        if !seen.insert(value.as_str()) {
            return Err(stdb_validate::ValidationError::field_duplicated(format!("{field}.{key}")));
        }
    }
    Ok(())
}

/// Answer to a predicate question.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionPredicateAnswerV1 {
    /// Name of the question.
    pub name: String,
    /// Probability that the statement is true, from 0 to 1.
    pub probability: f64,
}

/// Probability of one option of a choice question.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionChoiceProbabilityV1 {
    /// The `value` of the option.
    pub value: String,
    /// From 0 to 1.
    pub probability: f64,
}

/// Answer to a choice question.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionChoiceAnswerV1 {
    /// Name of the question.
    pub name: String,
    /// The `value` of the selected option.
    pub choice: String,
    /// `None` when the provider doesn't report one.
    pub confidence: Option<f64>,
    /// Only the options the provider reported, in question order.
    pub probabilities: Vec<DecisionChoiceProbabilityV1>,
}

/// Probability of one level of a score question.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionScoreProbabilityV1 {
    /// The `label` of the level.
    pub label: String,
    /// Zero-based index of the level.
    pub value: i64,
    /// From 0 to 1.
    pub probability: f64,
}

/// Answer to a score question.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionScoreAnswerV1 {
    /// Name of the question.
    pub name: String,
    /// Probability-weighted level index, so it can fall between two levels.
    pub score: f64,
    /// `None` when the provider doesn't report one.
    pub confidence: Option<f64>,
    /// Only the levels the provider reported, in question order.
    pub probabilities: Vec<DecisionScoreProbabilityV1>,
}

/// Answer to a question the provider declined.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionRefusalAnswerV1 {
    /// Name of the question.
    pub name: String,
}

/// One answer per question, in question order.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub enum DecisionAnswerV1 {
    /// Answer to a predicate question.
    Predicate(DecisionPredicateAnswerV1),
    /// Answer to a choice question.
    Choice(DecisionChoiceAnswerV1),
    /// Answer to a score question.
    Score(DecisionScoreAnswerV1),
    /// The provider declined this question. The other questions still have answers.
    Refusal(DecisionRefusalAnswerV1),
}

/// Tokens the provider billed for one response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, SpacetimeType)]
pub struct DecisionUsageV1 {
    /// Tokens sent.
    pub input_tokens: u64,
    /// Tokens received.
    pub output_tokens: u64,
}

/// What the provider answered.
#[derive(Debug, Clone, PartialEq, SpacetimeType)]
pub struct DecisionResponseV1 {
    /// The model the request named: the credentials' model, or the provider's default. Never text from the provider.
    pub model: String,
    /// One per question.
    pub answers: Vec<DecisionAnswerV1>,
    /// Billed tokens.
    pub usage: DecisionUsageV1,
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    pub fn choice(value: &str, description: Option<&str>) -> DecisionChoiceV1 {
        DecisionChoiceV1 {
            value: value.to_string(),
            description: description.map(str::to_string),
        }
    }

    pub fn level(label: &str, description: Option<&str>) -> DecisionLevelV1 {
        DecisionLevelV1 {
            label: label.to_string(),
            description: description.map(str::to_string),
        }
    }

    /// One question of each kind, named `refund`, `team` and `severity`.
    pub fn questions() -> Vec<DecisionQuestionV1> {
        vec![
            DecisionQuestionV1::predicate("refund", "Does the customer need a refund?"),
            DecisionQuestionV1::choice(
                "team",
                "Which team handles this?",
                vec![choice("billing", Some("Payments")), choice("technical", None)],
            ),
            DecisionQuestionV1::score(
                "severity",
                "How severe is the incident?",
                vec![level("Low", Some("Minor")), level("High", None), level("Critical", None)],
            ),
        ]
    }

    pub fn request(provider: DecisionProviderV1) -> DecisionRequestV1 {
        DecisionRequestV1 {
            provider,
            state: "Payments failing for 3 days".to_string(),
            questions: questions(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fixtures::*, *};

    fn error_of(request: &DecisionRequestV1) -> String {
        request.validate().unwrap_err().to_string()
    }

    #[test]
    fn accepts_a_request_with_every_question_kind() {
        assert!(request(DecisionProviderV1::Jev).validate().is_ok());
    }

    #[test]
    fn rejects_an_empty_state() {
        let mut request = request(DecisionProviderV1::Jev);
        request.state.clear();

        assert_eq!(error_of(&request), "E418: Field 'state' is required");
    }

    #[test]
    fn rejects_a_request_without_questions() {
        let mut request = request(DecisionProviderV1::OpenAi);
        request.questions.clear();

        assert!(error_of(&request).contains("Field 'questions' must be at least 1"));
    }

    #[test]
    fn rejects_duplicate_question_names() {
        let mut request = request(DecisionProviderV1::Jev);
        request.questions[1].name = "refund".to_string();

        assert!(error_of(&request).contains("Field 'questions[1].name' must be unique"));
    }

    #[test]
    fn rejects_a_choice_question_with_a_single_option() {
        let mut request = request(DecisionProviderV1::Jev);
        request.questions[1].kind = DecisionQuestionKindV1::Choice(vec![choice("only", None)]);

        assert!(error_of(&request).contains("Field 'questions[1].choices' must be at least 2"));
    }

    #[test]
    fn rejects_duplicate_choice_values() {
        let mut request = request(DecisionProviderV1::Jev);
        request.questions[1].kind = DecisionQuestionKindV1::Choice(vec![choice("a", None), choice("a", None)]);

        assert!(error_of(&request).contains("Field 'questions[1].choices[1].value' must be unique"));
    }

    #[test]
    fn rejects_a_score_question_with_too_many_levels() {
        let mut request = request(DecisionProviderV1::Jev);
        let levels = (0..11).map(|n| level(&format!("level {n}"), None)).collect();
        request.questions[2].kind = DecisionQuestionKindV1::Score(levels);

        assert!(error_of(&request).contains("Field 'questions[2].levels' must be at most 10"));
    }

    #[test]
    fn rejects_an_empty_level_label() {
        let mut request = request(DecisionProviderV1::Jev);
        request.questions[2].kind = DecisionQuestionKindV1::Score(vec![level("", None), level("High", None)]);

        assert!(error_of(&request).contains("Field 'questions[2].levels[0].label' is required"));
    }
}
