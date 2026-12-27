use serde::Deserialize;
use spacetimedb::{
    ProcedureContext, TimeDuration,
    http::{Body, Request, Response, Timeout},
};
use std::time::Duration;

use crate::PushEnvAccess;

const FCM_ERROR_TYPE: &str = "type.googleapis.com/google.firebase.fcm.v1.FcmError";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Sent,
    Unregistered,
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
        404 => {
            if unregistered(response.into_body()) {
                Outcome::Unregistered
            } else {
                Outcome::Rejected("FCM")
            }
        },
        _ => failure(&response, "FCM"),
    }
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

fn unregistered(body: Body) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&body.into_bytes()) else {
        return false;
    };
    value["error"]["details"].as_array().is_some_and(|details| {
        details
            .iter()
            .any(|detail| detail["@type"] == FCM_ERROR_TYPE && detail["errorCode"] == "UNREGISTERED")
    })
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
    fn expires_only_explicit_unregistered_tokens() {
        let detail = format!(r#"{{"error":{{"details":[{{"@type":"{FCM_ERROR_TYPE}","errorCode":"UNREGISTERED"}}]}}}}"#);
        assert_eq!(simulate(response(404, &detail)), Outcome::Unregistered);
        assert_eq!(
            simulate(response(404, r#"{"error":{"status":"NOT_FOUND"}}"#)),
            Outcome::Rejected("FCM")
        );
        assert_eq!(simulate(response(400, &detail)), Outcome::Rejected("FCM"));
        assert_eq!(simulate(response(401, "")), Outcome::Rejected("FCM"));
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
