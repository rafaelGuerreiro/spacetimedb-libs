use crate::{DecisionProviderV1, types::validate_text};
use spacetimedb::{ReducerContext, Table};
use std::fmt;
use stdb_error::{DbError, DbResult, ResultExt};
use stdb_validate::ValidationError;

const MAX_API_KEY_LEN: usize = 512;
const MAX_URL_LEN: usize = 2_048;
const MAX_MODEL_LEN: usize = 256;

#[expect(
    unused_qualifications,
    missing_docs,
    reason = "the table macro generates an undocumented accessor trait with fully qualified paths that the lints blame on the attribute"
)]
mod table {
    use crate::DecisionProviderV1;
    use spacetimedb::{Timestamp, table};

    /// The API token for one provider. The table is private: clients can't subscribe to it.
    #[table(accessor = stdb_decision_token_v1, name = "stdb_decision_token_v1", private, cache_policy = required_on_disk)]
    pub struct StdbDecisionTokenV1 {
        /// Provider the token belongs to.
        #[primary_key]
        pub provider: DecisionProviderV1,
        /// Secret sent to the provider. Never logged.
        pub api_key: String,
        /// Full URL of the decisions endpoint. `None` uses the provider's own endpoint.
        pub endpoint_url: Option<String>,
        /// Model sent in the request. `None` uses the provider's default model.
        pub model: Option<String>,
        /// Last time the token was saved.
        pub updated_at: Timestamp,
    }
}

pub use table::{StdbDecisionTokenV1, stdb_decision_token_v1};

// Hand-written so that logging a row can never print the key.
impl fmt::Debug for StdbDecisionTokenV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StdbDecisionTokenV1")
            .field("provider", &self.provider)
            .field("api_key", &"<redacted>")
            .field("endpoint_url", &self.endpoint_url)
            .field("model", &self.model)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

/// Saves and removes provider API tokens.
pub trait DecisionTokenExt {
    /// Saves the API token for `provider`, replacing the previous one.
    ///
    /// There is no built-in reducer for this on purpose: any client could call it. Wrap it in your own
    /// reducer and check who is calling.
    ///
    /// `endpoint_url` and `model` override the provider's defaults, for example to reach Jev through a gateway.
    fn register_decision_token(
        &self,
        provider: DecisionProviderV1,
        api_key: &str,
        endpoint_url: Option<&str>,
        model: Option<&str>,
    ) -> DbResult<()>;

    /// Deletes the token for `provider`. Fails when there is none.
    fn remove_decision_token(&self, provider: DecisionProviderV1) -> DbResult<()>;
}

impl DecisionTokenExt for ReducerContext {
    fn register_decision_token(
        &self,
        provider: DecisionProviderV1,
        api_key: &str,
        endpoint_url: Option<&str>,
        model: Option<&str>,
    ) -> DbResult<()> {
        validate_token(api_key, endpoint_url, model)?;

        let row = StdbDecisionTokenV1 {
            provider,
            api_key: api_key.to_string(),
            endpoint_url: endpoint_url.map(str::to_string),
            model: model.map(str::to_string),
            updated_at: self.timestamp,
        };

        let tokens = self.db.stdb_decision_token_v1();
        if tokens.provider().find(provider).is_some() {
            tokens.provider().update(row);
        } else {
            tokens
                .try_insert(row)
                .map_internal_ctx(format!("failed to save the {} token", provider.label()))?;
        }

        log::info!(
            "decision token registered: provider={}, sender={}",
            provider.label(),
            self.sender()
        );
        Ok(())
    }

    fn remove_decision_token(&self, provider: DecisionProviderV1) -> DbResult<()> {
        if !self.db.stdb_decision_token_v1().provider().delete(provider) {
            return Err(DbError::NotFound(format!("no {} token is registered", provider.label())));
        }
        Ok(())
    }
}

#[must_use = "a validation result must be checked"]
fn validate_token(api_key: &str, endpoint_url: Option<&str>, model: Option<&str>) -> DbResult<()> {
    validate_text("api_key", api_key, 1, MAX_API_KEY_LEN)?;
    // The key goes into a header, where anything but visible ASCII is rejected or changes the request.
    if !api_key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(ValidationError::field_invalid(
            "api_key",
            "must only contain visible ASCII characters",
        ));
    }

    if let Some(url) = endpoint_url {
        validate_text("endpoint_url", url, 1, MAX_URL_LEN)?;
        // The bearer token is sent to this URL, so plain HTTP would expose it.
        if !url.starts_with("https://") {
            return Err(ValidationError::field_invalid("endpoint_url", "must start with https://"));
        }
    }

    if let Some(model) = model {
        validate_text("model", model, 1, MAX_MODEL_LEN)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetimedb::Timestamp;

    #[test]
    fn debug_output_never_contains_the_api_key() {
        let row = StdbDecisionTokenV1 {
            provider: DecisionProviderV1::OpenAi,
            api_key: "sk-secret-value".to_string(),
            endpoint_url: None,
            model: None,
            updated_at: Timestamp::UNIX_EPOCH,
        };

        let debug = format!("{row:?}");

        assert!(!debug.contains("sk-secret-value"), "{debug}");
        assert!(debug.contains("<redacted>"), "{debug}");
    }

    #[test]
    fn accepts_a_key_with_overrides() {
        assert!(
            validate_token(
                "sk-abc_123",
                Some("https://api.venice.ai/api/v1/decisions"),
                Some("jev-latest")
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_an_empty_key() {
        assert_eq!(
            validate_token("", None, None).unwrap_err().to_string(),
            "E418: Field 'api_key' is required"
        );
    }

    #[test]
    fn rejects_a_key_that_cannot_be_a_header_value() {
        for key in ["has space", "line\nbreak", "ünïcode"] {
            let err = validate_token(key, None, None).unwrap_err().to_string();
            assert_eq!(
                err, "E418: Field 'api_key' must only contain visible ASCII characters",
                "{key:?}"
            );
        }
    }

    #[test]
    fn rejects_an_endpoint_without_https() {
        let err = validate_token("key", Some("http://gateway.example/v1/decisions"), None)
            .unwrap_err()
            .to_string();

        assert_eq!(err, "E418: Field 'endpoint_url' must start with https://");
    }

    #[test]
    fn rejects_an_empty_model_override() {
        assert!(validate_token("key", None, Some("")).is_err());
    }
}
