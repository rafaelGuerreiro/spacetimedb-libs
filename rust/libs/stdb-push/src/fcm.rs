use serde::Deserialize;
use spacetimedb::{
    ProcedureContext, TimeDuration,
    http::{Body, Request, Response, Timeout},
};
use std::time::Duration;
use stdb_error::DbResult;
use stdb_validate::{ValidationError, validate};

use crate::PushEnvAccess;

const FCM_ERROR_TYPE: &str = "type.googleapis.com/google.firebase.fcm.v1.FcmError";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Sent,
    InvalidToken,
    Retry(Duration),
    Rejected(&'static str),
}

pub(crate) fn send(ctx: &ProcedureContext, token: &str, title: &str, body: &str) -> Outcome {
    let (Some(project), Some(helper), Some(secret)) = (
        ctx.env.STDB_PUSH_PROJECT_ID(),
        ctx.env.STDB_PUSH_TOKEN_HELPER_URL(),
        ctx.env.STDB_PUSH_TOKEN_HELPER_SECRET(),
    ) else {
        return Outcome::Rejected("missing push configuration");
    };
    send_with(&project, &helper, &secret, token, title, body, |request| {
        ctx.http.send(request).map_err(|_| ())
    })
}

fn send_with(
    project: &str,
    helper: &str,
    secret: &str,
    token: &str,
    title: &str,
    body: &str,
    mut send: impl FnMut(Request<String>) -> Result<Response, ()>,
) -> Outcome {
    if validate_notification(title, body).is_err() {
        return Outcome::Rejected("invalid notification");
    }
    if project.is_empty()
        || !project
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || !helper.starts_with("https://")
        || !valid_bearer(secret)
    {
        return Outcome::Rejected("invalid push configuration");
    }
    let helper_request = request(helper, secret, "{}".into());
    let Ok(helper_request) = helper_request else {
        return Outcome::Rejected("invalid token helper request");
    };
    if helper_request.uri().host().is_none() {
        return Outcome::Rejected("invalid token helper URL");
    }
    let Ok(response) = send(helper_request) else {
        return Outcome::Retry(Duration::ZERO);
    };
    if !response.status().is_success() {
        return failure(&response, "token helper");
    }
    let Ok(credentials) = serde_json::from_slice::<AccessToken>(&response.into_body().into_bytes()) else {
        return Outcome::Rejected("invalid token helper response");
    };
    if !valid_bearer(&credentials.access_token) {
        return Outcome::Rejected("invalid helper access token");
    }

    let endpoint = format!("https://fcm.googleapis.com/v1/projects/{project}/messages:send");
    let payload = serde_json::json!({"message": {"token": token, "notification": {"title": title, "body": body}}});
    let Ok(fcm_request) = request(&endpoint, &credentials.access_token, payload.to_string()) else {
        return Outcome::Rejected("invalid FCM request");
    };
    let Ok(response) = send(fcm_request) else {
        return Outcome::Retry(Duration::ZERO);
    };
    match response.status().as_u16() {
        200..=299 => Outcome::Sent,
        status @ (400 | 404) => {
            if invalid_token(status, response.into_body()) {
                Outcome::InvalidToken
            } else {
                Outcome::Rejected("FCM")
            }
        },
        _ => failure(&response, "FCM"),
    }
}

pub(crate) fn validate_notification(title: &str, body: &str) -> DbResult<()> {
    for (name, value, max_bytes) in [("title", title, 200), ("body", body, 500)] {
        validate()
            .string()
            .name(name)
            .range(1..=max_bytes)
            .max_bytes(max_bytes)
            .validate(value)?;
        if value.chars().any(char::is_control) {
            return Err(ValidationError::field_invalid(name, "must not contain control characters"));
        }
    }
    Ok(())
}

fn request(uri: &str, bearer: &str, body: String) -> Result<Request<String>, ()> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header("Authorization", format!("Bearer {bearer}"))
        .header("Content-Type", "application/json")
        .extension(Timeout::from(TimeDuration::from(Duration::from_secs(10))))
        .body(body)
        .map_err(|_| ())
}

fn valid_bearer(bearer: &str) -> bool {
    !bearer.is_empty() && bearer.len() <= 8192 && bearer.bytes().all(|byte| byte.is_ascii_graphic())
}

fn failure(response: &Response, provider: &'static str) -> Outcome {
    match response.status().as_u16() {
        408 | 429 | 500..=599 => match response.headers().get("Retry-After") {
            None => Outcome::Retry(Duration::ZERO),
            Some(value) => match value.to_str().ok().and_then(|value| value.parse().ok()) {
                Some(seconds) => Outcome::Retry(Duration::from_secs(seconds)),
                // Without a known lower bound, sending again could violate the upstream limit.
                None => Outcome::Rejected("unsupported Retry-After"),
            },
        },
        _ => Outcome::Rejected(provider),
    }
}

#[derive(Deserialize)]
struct AccessToken {
    access_token: String,
}

fn invalid_token(status: u16, body: Body) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&body.into_bytes()) else {
        return false;
    };
    let error = &value["error"];
    let Some(details) = error["details"].as_array() else {
        return false;
    };
    let has_code = |detail: &serde_json::Value, code: &str| detail["@type"] == FCM_ERROR_TYPE && detail["errorCode"] == code;
    match status {
        404 => details.iter().any(|detail| has_code(detail, "UNREGISTERED")),
        // The send path validates the fixed notification payload. Mixed or generic details can still
        // indicate a different request error, so require an unambiguous FCM-specific response.
        400 => {
            error["status"] == "INVALID_ARGUMENT"
                && matches!(details.as_slice(), [detail] if has_code(detail, "INVALID_ARGUMENT"))
        },
        _ => false,
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn response(status: u16, body: &str) -> Response {
        Response::builder()
            .status(status)
            .body(Body::from_bytes(body.to_owned()))
            .unwrap()
    }

    fn simulate(fcm_response: Response) -> Outcome {
        let mut fcm_response = Some(fcm_response);
        let mut calls = 0;
        let outcome = send_with(
            "mobile-project",
            "https://auth.example.test/token",
            "helper-secret",
            "device-token",
            "Hi",
            "Open the app",
            |request| {
                calls += 1;
                assert_eq!(request.method(), "POST");
                assert_eq!(request.headers()["content-type"], "application/json");
                if calls == 1 {
                    assert_eq!(request.uri(), "https://auth.example.test/token");
                    assert_eq!(request.headers()["authorization"], "Bearer helper-secret");
                    assert_eq!(request.body(), "{}");
                    return Ok(response(200, r#"{"access_token":"short-lived"}"#));
                }
                assert_eq!(
                    request.uri(),
                    "https://fcm.googleapis.com/v1/projects/mobile-project/messages:send"
                );
                assert_eq!(request.headers()["authorization"], "Bearer short-lived");
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(request.body()).unwrap(),
                    serde_json::json!({"message":{"token":"device-token","notification":{"title":"Hi","body":"Open the app"}}})
                );
                Ok(fcm_response.take().unwrap())
            },
        );
        assert_eq!(calls, 2);
        outcome
    }

    #[test]
    fn sends_fcm_v1_request() {
        assert_eq!(
            simulate(response(200, r#"{"name":"projects/mobile-project/messages/1"}"#)),
            Outcome::Sent
        );
    }

    #[test]
    fn expires_explicit_unregistered_tokens_on_404() {
        let detail = format!(r#"{{"error":{{"details":[{{"@type":"{FCM_ERROR_TYPE}","errorCode":"UNREGISTERED"}}]}}}}"#);
        assert_eq!(simulate(response(404, &detail)), Outcome::InvalidToken);
        assert_eq!(
            simulate(response(404, r#"{"error":{"status":"NOT_FOUND"}}"#)),
            Outcome::Rejected("FCM")
        );
        assert_eq!(simulate(response(400, &detail)), Outcome::Rejected("FCM"));
        assert_eq!(simulate(response(401, "")), Outcome::Rejected("FCM"));
    }

    #[test]
    fn expires_token_specific_400_but_preserves_unrelated_errors() {
        let detail = format!(r#"{{"@type":"{FCM_ERROR_TYPE}","errorCode":"INVALID_ARGUMENT"}}"#);
        let field_violation = r#"{"@type":"type.googleapis.com/google.rpc.BadRequest","fieldViolations":[{"field":"message.notification.title"}]}"#;
        let invalid_argument = |details: &str| format!(r#"{{"error":{{"status":"INVALID_ARGUMENT","details":[{details}]}}}}"#);
        assert_eq!(simulate(response(400, &invalid_argument(&detail))), Outcome::InvalidToken);
        for details in [
            String::new(),
            field_violation.to_owned(),
            format!("{detail},{field_violation}"),
            format!(r#"{{"@type":"{FCM_ERROR_TYPE}","errorCode":"SENDER_ID_MISMATCH"}}"#),
        ] {
            assert_eq!(simulate(response(400, &invalid_argument(&details))), Outcome::Rejected("FCM"));
        }
        assert_eq!(simulate(response(403, &invalid_argument(&detail))), Outcome::Rejected("FCM"));
    }

    #[test]
    fn malformed_payload_never_reaches_the_transport() {
        let mut calls = 0;
        let outcome = send_with(
            "mobile-project",
            "https://auth.example.test/token",
            "secret",
            "device-token",
            "\u{0000}",
            "body",
            |_| {
                calls += 1;
                Err(())
            },
        );
        assert_eq!(calls, 0);
        assert_eq!(outcome, Outcome::Rejected("invalid notification"));
    }

    #[test]
    fn honors_numeric_retry_after_and_retries_transient_http_errors() {
        let mut rate_limited = response(429, "");
        rate_limited.headers_mut().insert("retry-after", "300".parse().unwrap());
        assert_eq!(simulate(rate_limited), Outcome::Retry(Duration::from_secs(300)));
        assert_eq!(simulate(response(503, "")), Outcome::Retry(Duration::ZERO));
    }

    #[test]
    fn credential_failure_never_reaches_fcm() {
        let mut calls = 0;
        let outcome = send_with(
            "mobile-project",
            "https://auth.example.test/token",
            "helper-secret",
            "device-token",
            "Hi",
            "Open the app",
            |_| {
                calls += 1;
                Ok(response(401, ""))
            },
        );
        assert_eq!(calls, 1);
        assert_eq!(outcome, Outcome::Rejected("token helper"));
    }
}
