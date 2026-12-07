use crate::{DecisionCredentials, DecisionProviderV1, DecisionQuestionV1, DecisionRequestV1, DecisionResponseV1, jev, openai};
use spacetimedb::{
    ProcedureContext, TimeDuration,
    http::{Request, Timeout},
};
use stdb_error::{DbError, DbResult, ErrorMapper};

const SNIPPET_CHARS: usize = 500;

/// Workflow 1: call a provider from your own procedure and use the answer right away.
///
/// A procedure can't hold a transaction while it waits for HTTP, so this method opens no transaction of its own.
/// Procedures return plain `SpacetimeType` values, not `DbResult`: map the error with
/// `.map_err(|err| err.to_string())` or let it panic, as fits your API.
pub trait DecisionProcedureExt {
    /// Sends `request` with `credentials`, which your procedure builds from `ctx.env` for each call.
    ///
    /// The HTTP call ends after the credentials' timeout (10 seconds unless [`DecisionCredentials::timeout`] says
    /// otherwise) and fails with a transient error. The procedure holds its instance until then.
    fn decide(&self, credentials: &DecisionCredentials, request: &DecisionRequestV1) -> DbResult<DecisionResponseV1>;
}

impl DecisionProcedureExt for ProcedureContext {
    fn decide(&self, credentials: &DecisionCredentials, request: &DecisionRequestV1) -> DbResult<DecisionResponseV1> {
        attempt(self, credentials, request).map_err(|failure| failure.error)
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
    pub(crate) fn permanent(error: DbError) -> Self {
        Self { error, transient: false }
    }

    fn transient(error: DbError) -> Self {
        Self { error, transient: true }
    }
}

/// One call with `credentials`. `decide` and the queue share it; only the queue uses `transient`.
pub(crate) fn attempt(
    ctx: &ProcedureContext,
    credentials: &DecisionCredentials,
    request: &DecisionRequestV1,
) -> Result<DecisionResponseV1, Failure> {
    request.validate().map_err(Failure::permanent)?;
    send(ctx, credentials, request)
}

fn send(
    ctx: &ProcedureContext,
    credentials: &DecisionCredentials,
    request: &DecisionRequestV1,
) -> Result<DecisionResponseV1, Failure> {
    let provider = request.provider;
    let label = provider.label();
    let endpoint_url = credentials.endpoint_url_or(provider.default_endpoint_url());
    let model = credentials.model_or(provider.default_model());

    let body = match provider {
        DecisionProviderV1::Jev => jev::build_body(model, request),
        DecisionProviderV1::OpenAi => openai::build_body(model, request),
    }
    .map_err(Failure::permanent)?;

    let http_request = Request::builder()
        .method("POST")
        .uri(endpoint_url)
        .header("Authorization", format!("Bearer {}", credentials.api_key()))
        .header("Content-Type", "application/json")
        .extension(Timeout::from(TimeDuration::from(credentials.timeout_value())))
        .body(body)
        .map_err(|err| Failure::permanent(err.map_internal_error_ctx(format!("failed to build the {label} request"))))?;

    let response = ctx.http.send(http_request).map_err(|err| {
        Failure::transient(err.map_internal_error_ctx(format!("request to {label} at {endpoint_url} failed")))
    })?;

    let (parts, body) = response.into_parts();
    interpret_response(
        provider,
        credentials.api_key(),
        &request.questions,
        parts.status.as_u16(),
        &body.into_bytes(),
    )
}

fn interpret_response(
    provider: DecisionProviderV1,
    api_key: &str,
    questions: &[DecisionQuestionV1],
    status: u16,
    body: &[u8],
) -> Result<DecisionResponseV1, Failure> {
    let label = provider.label();
    if !(200..=299).contains(&status) {
        log::debug!("{label} error response: status={status}, body={}", snippet(body, api_key));
        return Err(match status {
            429 => Failure::transient(DbError::RateLimited(format!("{label} rate limit reached"))),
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

/// Error bodies can echo the API key, and the error message reaches clients through the result row. The body only goes
/// to the debug log, with the key removed before the cut so a key at the edge can't survive half-way.
fn snippet(body: &[u8], api_key: &str) -> String {
    String::from_utf8_lossy(body)
        .replace(api_key, "[redacted]")
        .chars()
        .take(SNIPPET_CHARS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::fixtures::questions;

    fn interpret(provider: DecisionProviderV1, status: u16, body: &str) -> Result<DecisionResponseV1, Failure> {
        interpret_response(provider, "fake-test-key", &questions(), status, body.as_bytes())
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
    fn the_logged_body_never_contains_the_key_even_when_the_provider_echoes_it() {
        let body = format!(
            "{}Incorrect API key provided: fake-test-key. Also fake-test-key.",
            "x".repeat(450)
        );

        let logged = snippet(body.as_bytes(), "fake-test-key");

        assert!(!logged.contains("fake-test-key"), "{logged}");
        assert!(!logged.contains("fake-test"), "{logged}");
        assert!(logged.contains("[redacted]"), "{logged}");
        assert!(logged.chars().count() <= SNIPPET_CHARS);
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
    fn a_success_status_is_parsed_with_the_provider_format() {
        let body = r#"{"model": "gpt-6-luna", "usage": {"input_tokens": 1, "output_tokens": 0}, "answers": [
            {"type": "predicate", "name": "refund", "probability": 0.5},
            {"type": "refusal", "name": "team"},
            {"type": "refusal", "name": "severity"}]}"#;

        let response = interpret(DecisionProviderV1::OpenAi, 200, body).unwrap();

        assert_eq!(response.answers.len(), 3);
    }
}
