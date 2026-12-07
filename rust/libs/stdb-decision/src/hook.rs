use crate::{DecisionCredentials, DecisionProviderV1};
use spacetimedb::Environment;
use stdb_error::DbResult;

/// The function `#[stdb_decision::credentials]` marks: it reads the provider's key from the module's env.
pub type CredentialsHook = fn(&Environment, DecisionProviderV1) -> DbResult<DecisionCredentials>;

#[cfg(target_arch = "wasm32")]
#[expect(unsafe_code, reason = "links to the symbol that #[credentials] defines in the app crate")]
unsafe extern "Rust" {
    fn __stdb_decision_credentials_v1(env: &Environment, provider: DecisionProviderV1) -> DbResult<DecisionCredentials>;
}

#[cfg(target_arch = "wasm32")]
#[expect(unsafe_code, reason = "calls the symbol that #[credentials] defines in the app crate")]
pub(crate) fn credentials(env: &Environment, provider: DecisionProviderV1) -> DbResult<DecisionCredentials> {
    // SAFETY: `#[credentials]` defines the symbol with this exact signature, using the types re-exported from
    // this crate, so both sides always agree. A missing definition fails at link time.
    unsafe { __stdb_decision_credentials_v1(env, provider) }
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static NATIVE_HOOK: std::cell::Cell<Option<CredentialsHook>> = const { std::cell::Cell::new(None) };
}

/// Sets the credentials function for native builds (`cargo test`), where `#[credentials]` only type-checks it.
#[cfg(not(target_arch = "wasm32"))]
pub fn set_native_credentials(hook: Option<CredentialsHook>) {
    NATIVE_HOOK.with(|cell| cell.set(hook));
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn credentials(env: &Environment, provider: DecisionProviderV1) -> DbResult<DecisionCredentials> {
    let Some(hook) = NATIVE_HOOK.with(|cell| cell.get()) else {
        return Err(stdb_error::DbError::internal(
            "no decision credentials function set; call stdb_decision::set_native_credentials in native tests",
        ));
    };
    hook(env, provider)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn keys(_env: &Environment, provider: DecisionProviderV1) -> DbResult<DecisionCredentials> {
        match provider {
            DecisionProviderV1::Jev => DecisionCredentials::new("jev-test-key"),
            DecisionProviderV1::OpenAi => DecisionCredentials::require("STDB_DECISION_OPENAI_API_KEY", None),
        }
    }

    fn env() -> Environment {
        Environment::default()
    }

    #[test]
    fn resolves_through_the_native_function() {
        set_native_credentials(Some(keys));

        let credentials = credentials(&env(), DecisionProviderV1::Jev).unwrap();

        assert_eq!(credentials.api_key(), "jev-test-key");
        set_native_credentials(None);
    }

    #[test]
    fn a_missing_key_from_the_function_reaches_the_caller_as_not_found() {
        set_native_credentials(Some(keys));

        let err = credentials(&env(), DecisionProviderV1::OpenAi).unwrap_err().to_string();

        assert!(
            err.starts_with("E404: decision API key STDB_DECISION_OPENAI_API_KEY is not set"),
            "{err}"
        );
        set_native_credentials(None);
    }

    #[test]
    fn without_a_function_set_it_is_an_error() {
        set_native_credentials(None);

        let err = credentials(&env(), DecisionProviderV1::Jev).unwrap_err().to_string();

        assert!(err.contains("set_native_credentials"), "{err}");
    }
}
