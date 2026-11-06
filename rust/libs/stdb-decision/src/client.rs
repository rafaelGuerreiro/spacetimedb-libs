use crate::{
    DecisionProviderV1, DecisionQuestionV1, DecisionRequestV1, DecisionResponseV1, jev, openai, token::stdb_decision_token_v1,
};
use spacetimedb::{ProcedureContext, http::Request};
use stdb_error::{DbError, DbResult, ResultExt};

const SNIPPET_CHARS: usize = 500;

/// Workflow 1: call a provider from your own procedure and use the answer right away.
///
/// A procedure can't hold a transaction while it waits for HTTP, so these methods open their own short
/// transactions. Procedures return plain `SpacetimeType` values, not `DbResult`: map the error with
/// `.map_err(|err| err.to_string())` or let it panic, as fits your API.
pub trait DecisionProcedureExt {
    /// Sends `request` using the token stored for `request.provider` (see `register_decision_token`).
    fn decide(&mut self, request: &DecisionRequestV1) -> DbResult<DecisionResponseV1>;

    /// Sends `request` with a key you manage yourself. Uses the provider's default endpoint and model.
    fn decide_with_api_key(&self, api_key: &str, request: &DecisionRequestV1) -> DbResult<DecisionResponseV1>;
}

impl DecisionProcedureExt for ProcedureContext {
    fn decide(&mut self, request: &DecisionRequestV1) -> DbResult<DecisionResponseV1> {
        request.validate()?;

        let provider = request.provider;
        let token = self.try_with_tx(|tx| {
            tx.db.stdb_decision_token_v1().provider().find(provider).ok_or_else(|| {
                DbError::internal(format!(
                    "no {} token is registered; call register_decision_token first",
                    provider.label()
                ))
            })
        })?;

        let credentials = Credentials {
            api_key: &token.api_key,
            endpoint_url: token.endpoint_url.as_deref().unwrap_or(provider.default_endpoint_url()),
            model: token.model.as_deref().unwrap_or(provider.default_model()),
        };
        send(self, &credentials, request)
    }

    fn decide_with_api_key(&self, api_key: &str, request: &DecisionRequestV1) -> DbResult<DecisionResponseV1> {
        request.validate()?;

        let provider = request.provider;
        let credentials = Credentials {
            api_key,
            endpoint_url: provider.default_endpoint_url(),
            model: provider.default_model(),
        };
        send(self, &credentials, request)
    }
}

/// Deliberately not `Debug`, so the key can't end up in a log line by accident.
struct Credentials<'a> {
    api_key: &'a str,
    endpoint_url: &'a str,
    model: &'a str,
}

fn send(ctx: &ProcedureContext, credentials: &Credentials<'_>, request: &DecisionRequestV1) -> DbResult<DecisionResponseV1> {
    let provider = request.provider;
    let label = provider.label();

    let body = match provider {
        DecisionProviderV1::Jev => jev::build_body(credentials.model, request)?,
        DecisionProviderV1::OpenAi => openai::build_body(credentials.model, request)?,
    };

    let http_request = Request::builder()
        .method("POST")
        .uri(credentials.endpoint_url)
        .header("Authorization", format!("Bearer {}", credentials.api_key))
        .header("Content-Type", "application/json")
        .body(body)
        .map_internal_ctx(format!("failed to build the {label} request"))?;

    // The platform caps the total time of a procedure's HTTP request, so a slow answer surfaces as this error.
    let response = ctx
        .http
        .send(http_request)
        .map_internal_ctx(format!("request to {label} at {} failed", credentials.endpoint_url))?;

    let (parts, body) = response.into_parts();
    interpret_response(provider, &request.questions, parts.status.as_u16(), &body.into_bytes())
}

fn interpret_response(
    provider: DecisionProviderV1,
    questions: &[DecisionQuestionV1],
    status: u16,
    body: &[u8],
) -> DbResult<DecisionResponseV1> {
    let label = provider.label();
    if !(200..=299).contains(&status) {
        // Error bodies can echo parts of the API key, and this message reaches clients through the
        // result row. The body goes to the debug log, and the message keeps only the status.
        log::debug!("{label} error response: status={status}, body={}", snippet(body));
        return Err(match status {
            429 => DbError::RateLimited(format!("{label} rate limit reached")),
            _ => DbError::internal(format!("{label} returned status {status}")),
        });
    }

    match provider {
        DecisionProviderV1::Jev => jev::parse_response(questions, body),
        DecisionProviderV1::OpenAi => openai::parse_response(questions, body),
    }
}

fn snippet(body: &[u8]) -> String {
    String::from_utf8_lossy(body).chars().take(SNIPPET_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::fixtures::questions;

    fn interpret(provider: DecisionProviderV1, status: u16, body: &str) -> DbResult<DecisionResponseV1> {
        interpret_response(provider, &questions(), status, body.as_bytes())
    }

    #[test]
    fn a_rate_limit_is_reported_as_rate_limited() {
        let err = interpret(DecisionProviderV1::Jev, 429, "slow down").unwrap_err();

        assert!(matches!(err, DbError::RateLimited(_)));
        assert_eq!(err.to_string(), "E429: Jev rate limit reached");
    }

    #[test]
    fn other_failures_report_the_status_and_never_the_body() {
        let body = r#"{"error": {"message": "Incorrect API key provided: sk-secre***alue"}}"#;

        let err = interpret(DecisionProviderV1::OpenAi, 401, body).unwrap_err().to_string();

        assert_eq!(err, "E500: OpenAI returned status 401");
    }

    #[test]
    fn a_success_status_with_an_unexpected_body_is_a_parse_error() {
        let err = interpret(DecisionProviderV1::Jev, 200, "<html>maintenance</html>")
            .unwrap_err()
            .to_string();

        assert!(err.starts_with("E500: failed to parse Jev response: "), "{err}");
    }

    #[test]
    fn a_success_status_is_parsed_with_the_provider_format() {
        let body = r#"{"model": "gpt-6-luna", "usage": {"input_tokens": 1, "output_tokens": 0}, "answers": [
            {"type": "predicate", "name": "refund", "probability": 0.5},
            {"type": "refusal", "name": "team"},
            {"type": "refusal", "name": "severity"}]}"#;

        let response = interpret(DecisionProviderV1::OpenAi, 200, body).unwrap();

        assert_eq!(response.answers.len(), 3);
    }
}
