use crate::types::validate_text;
use std::{fmt, time::Duration};
use stdb_error::{DbError, DbResult};
use stdb_validate::{ValidationError, validate};

const MAX_API_KEY_LEN: usize = 512;
const MAX_URL_LEN: usize = 2_048;
const MAX_MODEL_LEN: usize = 256;
const MIN_TIMEOUT_MILLIS: u64 = 1_000;
const MAX_TIMEOUT_MILLIS: u64 = 180_000;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// What a call needs to reach a provider: the API key and, optionally, another endpoint, model and timeout.
///
/// The crate builds it from values your module reads from `spacetimedb::env`, uses it for one call and drops it.
/// It is not a `SpacetimeType` and no table holds it, so the key never reaches a row. `Debug` hides the key.
///
/// Every builder checks its value and names the field in the error, never the value itself.
#[derive(Clone, PartialEq, Eq)]
pub struct DecisionCredentials {
    api_key: String,
    endpoint_url: Option<String>,
    model: Option<String>,
    timeout: Duration,
}

impl DecisionCredentials {
    /// Credentials for the provider's own endpoint and default model. The key must be 1 to 512 visible ASCII
    /// characters, because it goes into a header.
    pub fn new(api_key: impl Into<String>) -> DbResult<Self> {
        let api_key = api_key.into();
        validate_api_key("api_key", &api_key)?;
        Ok(Self {
            api_key,
            endpoint_url: None,
            model: None,
            timeout: DEFAULT_TIMEOUT,
        })
    }

    /// Credentials from an env value, as read through `ctx.env.<NAME>()` on an `Option<String>` field.
    ///
    /// `env_name` only labels the errors. An absent value is `E404` and tells whoever publishes which variable
    /// to set, and a malformed one names the variable too.
    pub fn require(env_name: &str, value: Option<String>) -> DbResult<Self> {
        let Some(api_key) = value else {
            return Err(DbError::NotFound(format!(
                "decision API key {env_name} is not set; set it when you publish"
            )));
        };
        validate_api_key(env_name, &api_key)?;
        Ok(Self {
            api_key,
            endpoint_url: None,
            model: None,
            timeout: DEFAULT_TIMEOUT,
        })
    }

    /// Sends the request to this full URL instead of the provider's endpoint, for example a gateway. It must start
    /// with `https://`, because the key is sent along.
    pub fn endpoint_url(mut self, endpoint_url: impl Into<String>) -> DbResult<Self> {
        let endpoint_url = endpoint_url.into();
        validate_text("endpoint_url", &endpoint_url, 1, MAX_URL_LEN)?;
        if !endpoint_url.starts_with("https://") {
            return Err(ValidationError::field_invalid("endpoint_url", "must start with https://"));
        }
        self.endpoint_url = Some(endpoint_url);
        Ok(self)
    }

    /// Sends this model name instead of the provider's default.
    pub fn model(mut self, model: impl Into<String>) -> DbResult<Self> {
        let model = model.into();
        validate_text("model", &model, 1, MAX_MODEL_LEN)?;
        self.model = Some(model);
        Ok(self)
    }

    /// Gives up on one HTTP call after `timeout`, counted from the first byte sent to the last byte received. The
    /// default is 10 seconds. The range is 1 to 180 seconds: SpacetimeDB cuts a procedure's HTTP request off at 180
    /// seconds and silently clamps anything above, so a larger value is rejected instead of being cut short unnoticed.
    ///
    /// The call holds a procedure instance until it ends, so a short timeout frees it sooner when a provider hangs.
    /// A queued request never retries sooner than this value, see [`DecisionRetryV1`](crate::DecisionRetryV1).
    pub fn timeout(mut self, timeout: Duration) -> DbResult<Self> {
        let millis = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        validate()
            .number()
            .name("timeout")
            .range(MIN_TIMEOUT_MILLIS..=MAX_TIMEOUT_MILLIS)
            .validate(millis)?;
        self.timeout = timeout;
        Ok(self)
    }

    pub(crate) fn api_key(&self) -> &str {
        &self.api_key
    }

    pub(crate) fn endpoint_url_or<'a>(&'a self, default: &'a str) -> &'a str {
        self.endpoint_url.as_deref().unwrap_or(default)
    }

    pub(crate) fn timeout_value(&self) -> Duration {
        self.timeout
    }

    pub(crate) fn model_or<'a>(&'a self, default: &'a str) -> &'a str {
        self.model.as_deref().unwrap_or(default)
    }
}

impl fmt::Debug for DecisionCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecisionCredentials")
            .field("api_key", &"<redacted>")
            .field("endpoint_url", &self.endpoint_url)
            .field("model", &self.model)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// The key goes into a header, where anything but visible ASCII is rejected or changes the request.
#[must_use = "a validation result must be checked"]
fn validate_api_key(field: &str, api_key: &str) -> DbResult<()> {
    validate_text(field, api_key, 1, MAX_API_KEY_LEN)?;
    if !api_key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(ValidationError::field_invalid(
            field,
            "must only contain visible ASCII characters",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_contains_the_api_key() {
        let credentials = DecisionCredentials::new("sk-secret-value").unwrap();

        let debug = format!("{credentials:?}");

        assert!(!debug.contains("sk-secret-value"), "{debug}");
        assert!(debug.contains("<redacted>"), "{debug}");
    }

    #[test]
    fn accepts_a_key_with_overrides() {
        let credentials = DecisionCredentials::new("sk-abc_123")
            .and_then(|c| c.endpoint_url("https://decisions.invalid/v1/decisions"))
            .and_then(|c| c.model("jev-latest"))
            .unwrap();

        assert_eq!(
            credentials.endpoint_url_or("default"),
            "https://decisions.invalid/v1/decisions"
        );
        assert_eq!(credentials.model_or("default"), "jev-latest");
    }

    #[test]
    fn overrides_fall_back_to_the_provider_defaults() {
        let credentials = DecisionCredentials::new("key").unwrap();

        assert_eq!(credentials.endpoint_url_or("https://default"), "https://default");
        assert_eq!(credentials.model_or("default-model"), "default-model");
    }

    #[test]
    fn the_timeout_defaults_to_ten_seconds_and_must_stay_within_the_host_cap() {
        let credentials = DecisionCredentials::new("key").unwrap();
        assert_eq!(credentials.timeout_value(), Duration::from_secs(10));

        for ok in [Duration::from_secs(1), Duration::from_secs(180)] {
            assert_eq!(credentials.clone().timeout(ok).unwrap().timeout_value(), ok);
        }
        for bad in [Duration::from_millis(999), Duration::from_millis(180_001)] {
            assert!(credentials.clone().timeout(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn rejects_an_empty_key() {
        assert_eq!(
            DecisionCredentials::new("").unwrap_err().to_string(),
            "E418: Field 'api_key' is required"
        );
    }

    #[test]
    fn rejects_a_key_that_cannot_be_a_header_value_without_echoing_it() {
        for key in ["has space", "line\nbreak", "ünïcode"] {
            let err = DecisionCredentials::new(key).unwrap_err().to_string();
            assert_eq!(
                err, "E418: Field 'api_key' must only contain visible ASCII characters",
                "{key:?}"
            );
        }
    }

    #[test]
    fn rejects_a_key_over_the_length_limit() {
        assert!(DecisionCredentials::new("k".repeat(513)).is_err());
        assert!(DecisionCredentials::new("k".repeat(512)).is_ok());
    }

    #[test]
    fn rejects_an_endpoint_without_https() {
        let err = DecisionCredentials::new("key")
            .and_then(|c| c.endpoint_url("http://gateway.example/v1/decisions"))
            .unwrap_err()
            .to_string();

        assert_eq!(err, "E418: Field 'endpoint_url' must start with https://");
    }

    #[test]
    fn rejects_an_empty_model_override() {
        assert!(DecisionCredentials::new("key").and_then(|c| c.model("")).is_err());
    }

    #[test]
    fn an_absent_env_value_is_not_found_and_names_the_variable() {
        let err = DecisionCredentials::require("STDB_DECISION_OPENAI_API_KEY", None).unwrap_err();

        assert_eq!(
            err.to_string(),
            "E404: decision API key STDB_DECISION_OPENAI_API_KEY is not set; set it when you publish"
        );
    }

    #[test]
    fn a_malformed_env_value_names_the_variable_and_not_the_value() {
        let err = DecisionCredentials::require("STDB_DECISION_JEV_API_KEY", Some("bad key".to_string()))
            .unwrap_err()
            .to_string();

        assert_eq!(
            err,
            "E418: Field 'STDB_DECISION_JEV_API_KEY' must only contain visible ASCII characters"
        );
    }

    #[test]
    fn a_present_env_value_builds_credentials() {
        assert!(DecisionCredentials::require("STDB_DECISION_JEV_API_KEY", Some("sk-test".to_string())).is_ok());
    }
}
