use crate::{DecisionCredentials, DecisionProviderV1};
use spacetimedb::{Identity, ReducerContext};
use stdb_error::DbResult;

/// Who is asking for a key. It holds nothing secret and is built by the crate for every call to the credentials function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionKeyQuery {
    /// The provider the request goes to.
    pub provider: DecisionProviderV1,
    /// The identity that queued the request. In a scheduled try `ctx.sender()` is the module itself, so read this
    /// field and never `ctx.sender()`.
    pub requester: Identity,
    /// The reference the caller passed when queuing. Empty means the app's default.
    pub credential_ref: String,
}

/// The function `#[stdb_decision::credentials]` marks. It reads the key from `ctx.env`, from the app's own tables, or
/// from both, and it only reads: in a scheduled try it runs in a transaction that commits.
pub type CredentialsHook = fn(&ReducerContext, &DecisionKeyQuery) -> DbResult<DecisionCredentials>;

#[cfg(target_arch = "wasm32")]
#[expect(unsafe_code, reason = "links to the symbol that #[credentials] defines in the app crate")]
unsafe extern "Rust" {
    fn __stdb_decision_credentials_v1(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials>;
}

#[cfg(target_arch = "wasm32")]
#[expect(unsafe_code, reason = "calls the symbol that #[credentials] defines in the app crate")]
pub(crate) fn credentials(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
    // SAFETY: `#[credentials]` defines the symbol with this exact signature, using the types re-exported from
    // this crate, so both sides always agree. A missing definition fails at link time.
    unsafe { __stdb_decision_credentials_v1(ctx, query) }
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
pub(crate) fn credentials(ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
    let Some(hook) = NATIVE_HOOK.with(|cell| cell.get()) else {
        return Err(stdb_error::DbError::internal(
            "no decision credentials function set; call stdb_decision::set_native_credentials in native tests",
        ));
    };
    hook(ctx, query)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn query(provider: DecisionProviderV1) -> DecisionKeyQuery {
        DecisionKeyQuery {
            provider,
            requester: Identity::from_byte_array([7; 32]),
            credential_ref: "user".to_string(),
        }
    }

    fn keys(_ctx: &ReducerContext, query: &DecisionKeyQuery) -> DbResult<DecisionCredentials> {
        match query.provider {
            DecisionProviderV1::Jev => DecisionCredentials::new("jev-test-key"),
            DecisionProviderV1::OpenAi => DecisionCredentials::require("STDB_DECISION_OPENAI_API_KEY", None),
        }
    }

    #[test]
    fn resolves_through_the_native_function() {
        set_native_credentials(Some(keys));

        let credentials = credentials(&ReducerContext::__dummy(), &query(DecisionProviderV1::Jev)).unwrap();

        assert_eq!(credentials.api_key(), "jev-test-key");
        set_native_credentials(None);
    }

    #[test]
    fn a_missing_key_from_the_function_reaches_the_caller_as_not_found() {
        set_native_credentials(Some(keys));

        let err = credentials(&ReducerContext::__dummy(), &query(DecisionProviderV1::OpenAi))
            .unwrap_err()
            .to_string();

        assert_eq!(
            err,
            "E404: decision API key STDB_DECISION_OPENAI_API_KEY is not set; set it when you publish"
        );
        set_native_credentials(None);
    }

    #[test]
    fn without_a_function_set_it_is_an_error() {
        set_native_credentials(None);

        let err = credentials(&ReducerContext::__dummy(), &query(DecisionProviderV1::Jev))
            .unwrap_err()
            .to_string();

        assert!(err.contains("set_native_credentials"), "{err}");
    }
}
