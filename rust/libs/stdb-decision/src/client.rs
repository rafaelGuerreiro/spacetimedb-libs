use crate::{
    DecisionProviderV1, DecisionQuestionV1, DecisionRequestV1, DecisionResponseV1, jev, openai, token::stdb_decision_token_v1,
};
use spacetimedb::{ProcedureContext, http::Request};
use stdb_error::{DbError, DbResult, ErrorMapper};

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
        attempt(self, request).map_err(|failure| failure.error)
    }

    fn decide_with_api_key(&self, api_key: &str, request: &DecisionRequestV1) -> DbResult<DecisionResponseV1> {
        request.validate()?;

        let provider = request.provider;
        let credentials = Credentials {
            api_key,
            endpoint_url: provider.default_endpoint_url(),
            model: provider.default_model(),
        };
        send(self, &credentials, request).map_err(|failure| failure.error)
    }
}

/// Why a call failed, and whether the same call can succeed later.
#[derive(Debug)]
pub(crate) struct Failure {
    pub error: DbError,
    /// True for a lost connection, a timeout, a rate limit or a provider-side error.
    pub transient: bool,
}

impl Failure {
    fn permanent(error: DbError) -> Self {
        Self { error, transient: false }
    }

    fn transient(error: DbError) -> Self {
        Self { error, transient: true }
    }
}

pub(crate) fn missing_token(provider: DecisionProviderV1) -> DbError {
    DbError::NotFound(format!(
        "no {} token is registered; call register_decision_token first",
        provider.label()
    ))
}

/// One call with the stored token. `decide` and the queue share it; only the queue uses `transient`.
pub(crate) fn attempt(ctx: &mut ProcedureContext, request: &DecisionRequestV1) -> Result<DecisionResponseV1, Failure> {
    request.validate().map_err(Failure::permanent)?;

    let provider = request.provider;
    let token = ctx
        .try_with_tx(|tx| {
            tx.db
                .stdb_decision_token_v1()
                .provider()
                .find(provider)
                .ok_or_else(|| missing_token(provider))
        })
        .map_err(Failure::permanent)?;

    let credentials = Credentials {
        api_key: &token.api_key,
        endpoint_url: token.endpoint_url.as_deref().unwrap_or(provider.default_endpoint_url()),
        model: token.model.as_deref().unwrap_or(provider.default_model()),
    };
    send(ctx, &credentials, request)
}

/// Deliberately not `Debug`, so the key can't end up in a log line by accident.
struct Credentials<'a> {
    api_key: &'a str,
    endpoint_url: &'a str,
    model: &'a str,
}

fn send(
    ctx: &ProcedureContext,
    credentials: &Credentials<'_>,
    request: &DecisionRequestV1,
) -> Result<DecisionResponseV1, Failure> {
    let provider = request.provider;
    let label = provider.label();

    let body = match provider {
        DecisionProviderV1::Jev => jev::build_body(credentials.model, request),
        DecisionProviderV1::OpenAi => openai::build_body(credentials.model, request),
    }
    .map_err(Failure::permanent)?;

    let http_request = Request::builder()
        .method("POST")
        .uri(credentials.endpoint_url)
        .header("Authorization", format!("Bearer {}", credentials.api_key))
        .header("Content-Type", "application/json")
        .body(body)
        .map_err(|err| Failure::permanent(err.map_internal_error_ctx(format!("failed to build the {label} request"))))?;

    // SpacetimeDB cuts a procedure's HTTP request off at 500 ms, so a slow answer surfaces as this error.
    let response = ctx.http.send(http_request).map_err(|err| {
        Failure::transient(err.map_internal_error_ctx(format!("request to {label} at {} failed", credentials.endpoint_url)))
    })?;

    let (parts, body) = response.into_parts();
    interpret_response(provider, &request.questions, parts.status.as_u16(), &body.into_bytes())
}

fn interpret_response(
    provider: DecisionProviderV1,
    questions: &[DecisionQuestionV1],
    status: u16,
    body: &[u8],
) -> Result<DecisionResponseV1, Failure> {
    let label = provider.label();
    if !(200..=299).contains(&status) {
        // Error bodies can echo parts of the API key, and this message reaches clients through the
        // result row. The body goes to the debug log, and the message keeps only the status.
        log::debug!("{label} error response: status={status}, body={}", snippet(body));
        return Err(match status {
            429 => Failure::transient(DbError::RateLimited(format!("{label} rate limit reached"))),
            // A timeout or a provider-side error (Jev uses 529 for "overloaded") can pass on a later try.
            408 | 500..=599 => Failure::transient(DbError::internal(format!("{label} returned status {status}"))),
            _ => Failure::permanent(DbError::internal(format!("{label} returned status {status}"))),
        });
    }

    match provider {
        DecisionProviderV1::Jev => jev::parse_response(questions, body),
        DecisionProviderV1::OpenAi => openai::parse_response(questions, body),
    }
    .map_err(Failure::permanent)
}

fn snippet(body: &[u8]) -> String {
    String::from_utf8_lossy(body).chars().take(SNIPPET_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::fixtures::questions;

    fn interpret(provider: DecisionProviderV1, status: u16, body: &str) -> Result<DecisionResponseV1, Failure> {
        interpret_response(provider, &questions(), status, body.as_bytes())
    }

    #[test]
    fn a_rate_limit_is_reported_as_rate_limited_and_can_be_retried() {
        let failure = interpret(DecisionProviderV1::Jev, 429, "slow down").unwrap_err();

        assert!(matches!(failure.error, DbError::RateLimited(_)));
        assert_eq!(failure.error.to_string(), "E429: Jev rate limit reached");
        assert!(failure.transient);
    }

    #[test]
    fn other_failures_report_the_status_and_never_the_body() {
        let body = r#"{"error": {"message": "Incorrect API key provided: sk-secre***alue"}}"#;

        let failure = interpret(DecisionProviderV1::OpenAi, 401, body).unwrap_err();

        assert_eq!(failure.error.to_string(), "E500: OpenAI returned status 401");
    }

    #[test]
    fn provider_side_errors_can_be_retried_and_rejected_requests_cannot() {
        for status in [408, 500, 503, 529] {
            assert!(
                interpret(DecisionProviderV1::Jev, status, "").unwrap_err().transient,
                "{status}"
            );
        }
        for status in [400, 401, 403, 404, 422] {
            assert!(
                !interpret(DecisionProviderV1::Jev, status, "").unwrap_err().transient,
                "{status}"
            );
        }
    }

    #[test]
    fn a_success_status_with_an_unexpected_body_is_a_permanent_parse_error() {
        let failure = interpret(DecisionProviderV1::Jev, 200, "<html>maintenance</html>").unwrap_err();

        assert!(
            failure.error.to_string().starts_with("E500: failed to parse Jev response: "),
            "{}",
            failure.error
        );
        assert!(!failure.transient);
    }

    #[test]
    fn a_missing_token_is_not_found() {
        let err = missing_token(DecisionProviderV1::OpenAi).to_string();

        assert_eq!(err, "E404: no OpenAI token is registered; call register_decision_token first");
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
