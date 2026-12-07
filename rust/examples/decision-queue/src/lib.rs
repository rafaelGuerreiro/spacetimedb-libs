//! Workflow 2: a reducer queues the request, and a handler runs when the answer returns.
//!
//! The key is the caller's own (`set_my_api_key`) or else the module's env key. Publish it with a key in the shell,
//! or register one, then open a ticket and read it back through the view:
//!
//! ```text
//! STDB_DECISION_OPENAI_API_KEY=sk-... spacetime publish <db>
//! spacetime call <db> set_my_api_key '{"openAi": {}}' '"sk-..."'
//! spacetime call <db> open_ticket '{"openAi": {}}' '"I cancelled on the 28th and I am still being charged."'
//! spacetime sql <db> 'SELECT * FROM vw_ticket_v1'
//! ```

#![expect(
    unused_qualifications,
    missing_docs,
    reason = "the table, reducer and procedure macros generate undocumented items with fully qualified paths that the lints blame on the attribute"
)]

use spacetimedb::{Identity, ReducerContext, SpacetimeType, Table, ViewContext, env, reducer, table, view};
use stdb_decision::{
    DecisionAnswerV1, DecisionChoiceV1, DecisionCompletedV1, DecisionCredentials, DecisionKeyQuery, DecisionLevelV1,
    DecisionOutcomeV1, DecisionProviderV1, DecisionQuestionV1, DecisionQueueExt, DecisionRequestV1, DecisionResponseV1,
    DecisionRetryV1, stdb_decision_result_v1,
};
use stdb_error::{DbError, DbResult, ResultExt};
use stdb_signal::Dispatch;
use stdb_validate::validate;

const MAX_TEXT_LEN: usize = 10_000;
/// A lost connection, a timeout or a rate limit is tried again. A rejected key is final on the first try.
const TRIAGE_RETRY: DecisionRetryV1 = DecisionRetryV1 {
    max_attempts: 3,
    delay_millis: 15_000,
};

/// The publish-time settings. `Option` lets the module publish without a key, and a call then fails with `E404`
/// that names the missing variable. Declare a key as a plain `String` to refuse the publish instead.
#[env]
pub struct Env {
    pub STDB_DECISION_JEV_API_KEY: Option<String>,
    pub STDB_DECISION_OPENAI_API_KEY: Option<String>,
}

/// A key that one user registered for themselves. Private, with no view, so no client can read it back.
#[table(accessor = user_api_key_v1, name = "user_api_key_v1", private, cache_policy = required_on_disk)]
pub struct UserApiKeyV1 {
    #[primary_key]
    #[auto_inc]
    pub key_id: u64,
    #[index(btree)]
    pub owner: Identity,
    pub provider: DecisionProviderV1,
    pub api_key: String,
}

/// Saves the caller's own key, replacing the previous one. A caller can only write their own row.
#[reducer(name = "set_my_api_key")]
pub fn set_my_api_key(ctx: &ReducerContext, provider: DecisionProviderV1, api_key: String) -> DbResult<()> {
    DecisionCredentials::new(api_key.as_str())?;
    delete_user_key(ctx, ctx.sender(), provider);
    ctx.db
        .user_api_key_v1()
        .try_insert(UserApiKeyV1 {
            key_id: 0,
            owner: ctx.sender(),
            provider,
            api_key,
        })
        .map_internal_ctx("failed to save the API key")?;
    Ok(())
}

fn delete_user_key(ctx: &ReducerContext, owner: Identity, provider: DecisionProviderV1) {
    for old in ctx
        .db
        .user_api_key_v1()
        .owner()
        .filter(owner)
        .filter(|row| row.provider == provider)
    {
        ctx.db.user_api_key_v1().key_id().delete(old.key_id);
    }
}

/// Shape "both": the requester's own key, else the module's env key. The reference `"system"` skips the user key.
/// It runs in the scheduled try too, where `ctx.sender()` is the module, so it reads `query.requester`.
#[stdb_decision::credentials]
fn credentials_for(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
    let user_key = if query.credential_ref == "system" {
        None
    } else {
        ctx.db
            .user_api_key_v1()
            .owner()
            .filter(query.requester)
            .find(|row| row.provider == query.provider)
            .map(|row| row.api_key)
    };
    if let Some(api_key) = user_key {
        return DecisionCredentials::new(api_key);
    }

    match query.provider {
        DecisionProviderV1::Jev => {
            DecisionCredentials::require("STDB_DECISION_JEV_API_KEY", ctx.env.STDB_DECISION_JEV_API_KEY())
        },
        DecisionProviderV1::OpenAi => {
            DecisionCredentials::require("STDB_DECISION_OPENAI_API_KEY", ctx.env.STDB_DECISION_OPENAI_API_KEY())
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

#[derive(Debug, PartialEq, SpacetimeType)]
pub enum TicketStatusV1 {
    Pending,
    Triaged(TriageV1),
    /// The error message, including the `E###` code.
    Failed(String),
}

#[table(accessor = ticket_v1, name = "ticket_v1", private, cache_policy = required_on_disk)]
pub struct TicketV1 {
    #[primary_key]
    #[auto_inc]
    pub ticket_id: u64,
    #[index(btree)]
    pub owner: Identity,
    pub text: String,
    pub status: TicketStatusV1,
}

/// Clients read their own tickets here, and see the triage as soon as the handler saves it.
#[view(accessor = vw_ticket_v1, name = "vw_ticket_v1", public)]
pub fn vw_ticket_v1(ctx: &ViewContext) -> Vec<TicketV1> {
    ctx.db.ticket_v1().owner().filter(ctx.sender()).collect()
}

/// Saves the ticket and queues the triage. Both commit together: if this reducer fails, nothing is queued.
// Every caller spends the module's API budget. Add a rate limit before you publish this.
#[reducer(name = "open_ticket")]
pub fn open_ticket(ctx: &ReducerContext, provider: DecisionProviderV1, text: String) -> DbResult<()> {
    validate()
        .string()
        .name("text")
        .range(1..=MAX_TEXT_LEN)
        .max_bytes(MAX_TEXT_LEN)
        .validate(&text)?;

    let ticket = ctx
        .db
        .ticket_v1()
        .try_insert(TicketV1 {
            ticket_id: 0,
            owner: ctx.sender(),
            text: text.clone(),
            status: TicketStatusV1::Pending,
        })
        .map_internal_ctx("failed to save the ticket")?;

    // The tag comes back in the handler, which uses it to find the ticket.
    ctx.request_decision_with_retry(
        triage_request(provider, text),
        &ticket.ticket_id.to_string(),
        "",
        TRIAGE_RETRY,
    )?;
    Ok(())
}

/// The one route of the module. `stdb-decision` emits `DecisionCompletedV1` into it.
#[stdb_signal::route]
fn route(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
    if let Some(done) = dispatch.emitted::<DecisionCompletedV1>() {
        return on_decision_completed(ctx, done);
    }
    Ok(())
}

/// Runs in its own transaction when the answer returns. An error rolls back what it wrote.
fn on_decision_completed(ctx: &ReducerContext, done: &DecisionCompletedV1) -> DbResult<()> {
    let ticket_id: u64 = done
        .tag
        .parse()
        .map_internal_ctx(format!("decision tag '{}' is not a ticket id", done.tag))?;
    let Some(mut ticket) = ctx.db.ticket_v1().ticket_id().find(ticket_id) else {
        return Err(DbError::NotFound(format!(
            "ticket {ticket_id} was deleted before its triage returned"
        )));
    };

    ticket.status = status_from(&done.outcome);
    ctx.db.ticket_v1().ticket_id().update(ticket);

    // The ticket now holds everything we need, so the stored result can go.
    ctx.db.stdb_decision_result_v1().request_id().delete(done.request_id);
    Ok(())
}

fn status_from(outcome: &DecisionOutcomeV1) -> TicketStatusV1 {
    match outcome {
        DecisionOutcomeV1::Succeeded(response) => match triage_from(response) {
            Ok(triage) => TicketStatusV1::Triaged(triage),
            Err(message) => TicketStatusV1::Failed(message),
        },
        DecisionOutcomeV1::Failed(message) => TicketStatusV1::Failed(message.clone()),
    }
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
    fn a_successful_outcome_becomes_a_triaged_ticket() {
        let status = status_from(&DecisionOutcomeV1::Succeeded(response(answers())));

        assert_eq!(
            status,
            TicketStatusV1::Triaged(TriageV1 {
                refund_probability: 0.9,
                team: "billing".to_string(),
                urgency: 1.5
            })
        );
    }

    #[test]
    fn a_refused_question_fails_the_ticket() {
        let mut answers = answers();
        answers[0] = DecisionAnswerV1::Refusal(DecisionRefusalAnswerV1 {
            name: "refund_needed".to_string(),
        });

        let status = status_from(&DecisionOutcomeV1::Succeeded(response(answers)));

        assert_eq!(
            status,
            TicketStatusV1::Failed("the provider refused at least one question".to_string())
        );
    }

    #[test]
    fn a_failed_outcome_keeps_the_error_message() {
        let status = status_from(&DecisionOutcomeV1::Failed("E429: OpenAI rate limit reached".to_string()));

        assert_eq!(status, TicketStatusV1::Failed("E429: OpenAI rate limit reached".to_string()));
    }
}
