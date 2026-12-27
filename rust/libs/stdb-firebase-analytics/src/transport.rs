use spacetimedb::{
    TimeDuration,
    http::{Request, Timeout},
};
use std::{fmt::Write, time::Duration};
use stdb_error::{DbResult, ResultExt};
use stdb_validate::validate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Received,
    Retry,
    Drop,
}

pub(crate) fn endpoint(firebase_app_id: &str, api_secret: &str) -> DbResult<String> {
    for (name, value) in [("firebase_app_id", firebase_app_id), ("api_secret", api_secret)] {
        validate().string().name(name).range(1..=256).max_bytes(256).validate(value)?;
    }
    let mut url = String::from("https://www.google-analytics.com/mp/collect?firebase_app_id=");
    push_query_value(&mut url, firebase_app_id)?;
    url.push_str("&api_secret=");
    push_query_value(&mut url, api_secret)?;
    Ok(url)
}

fn push_query_value(url: &mut String, value: &str) -> DbResult<()> {
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            url.push(char::from(byte));
        } else {
            write!(url, "%{byte:02X}").map_internal_ctx("failed to encode Firebase Analytics credentials")?;
        }
    }
    Ok(())
}

pub(crate) fn send(endpoint: &str, body: String, request: impl FnOnce(Request<String>) -> Result<u16, ()>) -> Outcome {
    let Ok(post) = Request::builder()
        .method("POST")
        .uri(endpoint)
        .header("Content-Type", "application/json")
        .extension(Timeout::from(TimeDuration::from(Duration::from_secs(5))))
        .body(body)
    else {
        return Outcome::Drop;
    };

    match request(post) {
        Ok(200..=299) => Outcome::Received,
        Err(()) | Ok(408 | 429 | 500..=599) => Outcome::Retry,
        Ok(_) => Outcome::Drop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_body;
    use serde_json::{Value, json};
    use spacetimedb::Timestamp;

    #[test]
    fn sends_a_firebase_app_stream_post() -> DbResult<()> {
        let endpoint = endpoint("1:42:android:abc", "fake&secret=+?")?;
        let now = Timestamp::from_micros_since_unix_epoch(1_234);
        let params = serde_json::Map::from_iter([("session_id".into(), json!(123))]);
        let body = event_body(now, "test_install", "tutorial_step_completed", &params)?;

        let outcome = send(&endpoint, body, |request| {
            assert_eq!(request.method(), "POST");
            assert_eq!(
                request.uri().to_string(),
                "https://www.google-analytics.com/mp/collect?firebase_app_id=1%3A42%3Aandroid%3Aabc&api_secret=fake%26secret%3D%2B%3F"
            );
            assert_eq!(request.headers()["content-type"], "application/json");
            let timeout = request.extensions().get::<Timeout>().map(|timeout| timeout.0);
            assert_eq!(timeout, Some(TimeDuration::from(Duration::from_secs(5))));
            let actual = serde_json::from_str::<Value>(request.body()).map_err(|_| ())?;
            assert_eq!(
                actual,
                json!({
                    "app_instance_id": "test_install",
                    "timestamp_micros": 1234,
                    "consent": { "ad_user_data": "DENIED", "ad_personalization": "DENIED" },
                    "events": [{ "name": "tutorial_step_completed", "params": { "session_id": 123 } }]
                })
            );
            Ok(204)
        });
        assert_eq!(outcome, Outcome::Received);
        Ok(())
    }

    #[test]
    fn classifies_mocked_http_failures() -> DbResult<()> {
        let endpoint = endpoint("app", "test")?;
        for response in [Err(()), Ok(408), Ok(429), Ok(500), Ok(503)] {
            assert_eq!(send(&endpoint, String::new(), |_| response), Outcome::Retry);
        }
        for status in [301, 400, 401, 403, 404, 413] {
            assert_eq!(send(&endpoint, String::new(), |_| Ok(status)), Outcome::Drop);
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_event_inputs() {
        let now = Timestamp::from_micros_since_unix_epoch(1_234);
        let mut params = serde_json::Map::new();
        assert!(event_body(now, "", "valid_event", &params).is_err());
        assert!(event_body(now, "instance", "firebase_reserved", &params).is_err());
        assert!(event_body(now, "instance", "session_start", &params).is_err());
        params.insert("illegal_type".into(), json!({"nested": true}));
        assert!(event_body(now, "instance", "valid_event", &params).is_err());
    }
}
