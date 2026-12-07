//! Proc-macro backend of `stdb-services`, `stdb-signal` and `stdb-decision`. Depend on those crates instead of this one.

use proc_macro::TokenStream;
use proc_macro2::{Ident, Span, TokenStream as TokenStream2, TokenTree};
use quote::quote;
use syn::{
    FnArg, ItemFn, Result, ReturnType, Token,
    ext::IdentExt,
    parse::{Parse, ParseStream},
    parse_macro_input,
};

struct Input {
    krate: TokenStream2,
    services: Ident,
    link_fn: Ident,
}

impl Parse for Input {
    fn parse(input: ParseStream) -> Result<Self> {
        let krate: TokenTree = input.parse()?;
        input.parse::<Token![,]>()?;
        let services = plain_ident(input.parse()?)?;
        input.parse::<Token![,]>()?;
        let link_fn = plain_ident(input.parse()?)?;
        input.parse::<Option<Token![,]>>()?;
        Ok(Self {
            krate: krate.into(),
            services,
            link_fn,
        })
    }
}

fn check_plain(name: &str, span: Span) -> Result<()> {
    if syn::parse_str::<Ident>(name).is_ok() {
        return Ok(());
    }
    Err(syn::Error::new(
        span,
        format!("`{name}` is not a plain identifier; pass the services and accessor names literally"),
    ))
}

fn plain_ident(ident: Ident) -> Result<Ident> {
    check_plain(&ident.to_string(), ident.span())?;
    Ok(ident)
}

fn ext_trait_ident(services: &Ident) -> Ident {
    Ident::new(&format!("{}Ext", services.unraw()), services.span())
}

/// Implementation of `stdb_services::impl_services!`; takes the `$crate` root, the services name and the accessor name.
#[doc(hidden)]
#[proc_macro]
pub fn impl_services_expand(input: TokenStream) -> TokenStream {
    let Input {
        krate,
        services,
        link_fn,
    } = parse_macro_input!(input as Input);
    let link_trait = ext_trait_ident(&services);

    quote! {
        pub trait #link_trait {
            fn #link_fn(&self) -> #services<'_>;
        }

        impl #link_trait for #krate::spacetimedb::ReducerContext {
            fn #link_fn(&self) -> #services<'_> {
                #services { ctx: self }
            }
        }

        pub struct #services<'a> {
            ctx: &'a #krate::spacetimedb::ReducerContext,
        }

        impl ::std::ops::Deref for #services<'_> {
            type Target = #krate::spacetimedb::ReducerContext;

            fn deref(&self) -> &Self::Target {
                self.ctx
            }
        }
    }
    .into()
}

fn check_route_signature(item: &ItemFn) -> Result<()> {
    let sig = &item.sig;
    if let Some(asyncness) = &sig.asyncness {
        return Err(syn::Error::new_spanned(asyncness, "a signal route cannot be `async`"));
    }
    if let Some(where_clause) = &sig.generics.where_clause {
        return Err(syn::Error::new_spanned(where_clause, "a signal route cannot be generic"));
    }
    if !sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&sig.generics, "a signal route cannot be generic"));
    }
    if let Some(variadic) = &sig.variadic {
        return Err(syn::Error::new_spanned(variadic, "a signal route cannot be variadic"));
    }
    if let Some(receiver) = sig.inputs.iter().find_map(|arg| match arg {
        FnArg::Receiver(receiver) => Some(receiver),
        FnArg::Typed(_) => None,
    }) {
        return Err(syn::Error::new_spanned(
            receiver,
            "a signal route is a free function and cannot take `self`",
        ));
    }
    if sig.inputs.len() != 2 {
        return Err(syn::Error::new(
            sig.paren_token.span.join(),
            "a signal route takes `(ctx: &ReducerContext, dispatch: &Dispatch<'_>)`",
        ));
    }
    if matches!(sig.output, ReturnType::Default) {
        return Err(syn::Error::new_spanned(sig, "a signal route must return `DbResult<()>`"));
    }
    Ok(())
}

fn expand_route(args: TokenStream2, item: ItemFn) -> Result<TokenStream2> {
    if !args.is_empty() {
        return Err(syn::Error::new_spanned(args, "`#[route]` takes no arguments"));
    }
    check_route_signature(&item)?;
    let name = &item.sig.ident;
    let ctx = Ident::new("ctx", Span::mixed_site());
    let dispatch = Ident::new("dispatch", Span::mixed_site());

    Ok(quote! {
        #item

        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        fn __stdb_signal_dispatch_v1(
            #ctx: &::stdb_signal::__private::ReducerContext,
            #dispatch: &::stdb_signal::Dispatch<'_>,
        ) -> ::stdb_signal::__private::DbResult<()> {
            #name(#ctx, #dispatch)
        }

        const _: ::stdb_signal::Route = #name;
    })
}

/// Implementation of `stdb_signal::route`; see its documentation.
#[doc(hidden)]
#[proc_macro_attribute]
pub fn route(args: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as ItemFn);
    expand_route(args.into(), item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn check_credentials_signature(item: &ItemFn) -> Result<()> {
    let sig = &item.sig;
    if let Some(asyncness) = &sig.asyncness {
        return Err(syn::Error::new_spanned(asyncness, "a credentials function cannot be `async`"));
    }
    if let Some(where_clause) = &sig.generics.where_clause {
        return Err(syn::Error::new_spanned(
            where_clause,
            "a credentials function cannot be generic",
        ));
    }
    if !sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &sig.generics,
            "a credentials function cannot be generic",
        ));
    }
    if let Some(variadic) = &sig.variadic {
        return Err(syn::Error::new_spanned(variadic, "a credentials function cannot be variadic"));
    }
    if let Some(receiver) = sig.inputs.iter().find_map(|arg| match arg {
        FnArg::Receiver(receiver) => Some(receiver),
        FnArg::Typed(_) => None,
    }) {
        return Err(syn::Error::new_spanned(
            receiver,
            "a credentials function is a free function and cannot take `self`",
        ));
    }
    if sig.inputs.len() != 2 {
        return Err(syn::Error::new(
            sig.paren_token.span.join(),
            "a credentials function takes `(env: &Environment, provider: DecisionProviderV1)`",
        ));
    }
    if matches!(sig.output, ReturnType::Default) {
        return Err(syn::Error::new_spanned(
            sig,
            "a credentials function must return `DbResult<DecisionCredentials>`",
        ));
    }
    Ok(())
}

fn expand_credentials(args: TokenStream2, item: ItemFn) -> Result<TokenStream2> {
    if !args.is_empty() {
        return Err(syn::Error::new_spanned(args, "`#[credentials]` takes no arguments"));
    }
    check_credentials_signature(&item)?;
    let name = &item.sig.ident;
    let env = Ident::new("env", Span::mixed_site());
    let provider = Ident::new("provider", Span::mixed_site());

    Ok(quote! {
        #item

        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        fn __stdb_decision_credentials_v1(
            #env: &::stdb_decision::__private::Environment,
            #provider: ::stdb_decision::DecisionProviderV1,
        ) -> ::stdb_decision::__private::DbResult<::stdb_decision::DecisionCredentials> {
            #name(#env, #provider)
        }

        const _: ::stdb_decision::CredentialsHook = #name;
    })
}

/// Implementation of `stdb_decision::credentials`; see its documentation.
#[doc(hidden)]
#[proc_macro_attribute]
pub fn credentials(args: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as ItemFn);
    expand_credentials(args.into(), item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forwarded_dollar_crate_is_a_diagnostic_not_a_panic() {
        let err = check_plain("$crate", Span::call_site()).err().map(|e| e.to_string());
        assert_eq!(
            err.as_deref(),
            Some("`$crate` is not a plain identifier; pass the services and accessor names literally")
        );
    }

    fn route_error(args: TokenStream2, item: TokenStream2) -> Option<String> {
        let item = syn::parse2::<ItemFn>(item).ok()?;
        expand_route(args, item).err().map(|e| e.to_string())
    }

    #[test]
    fn route_rejects_signatures_it_cannot_dispatch_to() {
        let cases = [
            (quote! { async fn r(a: &A, b: &B) -> R {} }, "cannot be `async`"),
            (quote! { fn r<T>(a: &A, b: &B) -> R {} }, "cannot be generic"),
            (quote! { fn r(a: &A, b: &B) -> R where A: X {} }, "cannot be generic"),
            (quote! { fn r(&self, b: &B) -> R {} }, "cannot take `self`"),
            (quote! { fn r(a: &A) -> R {} }, "takes `(ctx"),
            (quote! { fn r(a: &A, b: &B) {} }, "must return `DbResult<()>`"),
        ];
        for (item, expected) in cases {
            let err = route_error(TokenStream2::new(), item).unwrap_or_default();
            assert!(err.contains(expected), "{err}");
        }
    }

    fn route_error_columns(source: &str) -> Option<(usize, usize)> {
        let item = syn::parse_str::<ItemFn>(source).ok()?;
        let err = expand_route(TokenStream2::new(), item).err()?;
        let span = err.span();
        Some((span.start().column, span.end().column))
    }

    #[test]
    fn a_wrong_parameter_count_points_at_the_parameter_list() {
        let source = "fn r() -> R {}";
        let start = source.find('(').unwrap();
        assert_eq!(route_error_columns(source), Some((start, start + "()".len())));
    }

    #[test]
    fn a_where_clause_points_at_the_where_clause() {
        let source = "fn r(a: &A, b: &B) -> R where A: X {}";
        let start = source.find("where").unwrap();
        assert_eq!(route_error_columns(source), Some((start, start + "where A: X".len())));
    }

    #[test]
    fn route_takes_no_arguments() {
        let err = route_error(quote! { name = "x" }, quote! { fn r(a: &A, b: &B) -> R {} });
        assert_eq!(err.as_deref(), Some("`#[route]` takes no arguments"));
    }

    #[test]
    fn plain_and_raw_identifiers_are_accepted() {
        assert!(check_plain("billing", Span::call_site()).is_ok());
        assert!(check_plain("r#type", Span::call_site()).is_ok());
    }

    #[test]
    fn the_ext_trait_name_drops_the_raw_prefix() {
        let services = Ident::new_raw("Type", Span::call_site());
        assert_eq!(ext_trait_ident(&services).to_string(), "TypeExt");
    }

    fn credentials_error(args: TokenStream2, item: TokenStream2) -> Option<String> {
        let item = syn::parse2::<ItemFn>(item).ok()?;
        expand_credentials(args, item).err().map(|e| e.to_string())
    }

    #[test]
    fn credentials_rejects_signatures_it_cannot_call() {
        let cases = [
            (quote! { async fn k(a: &A, b: B) -> R {} }, "cannot be `async`"),
            (quote! { fn k<T>(a: &A, b: B) -> R {} }, "cannot be generic"),
            (quote! { fn k(a: &A, b: B) -> R where A: X {} }, "cannot be generic"),
            (quote! { fn k(&self, b: B) -> R {} }, "cannot take `self`"),
            (quote! { fn k(a: &A) -> R {} }, "takes `(env"),
            (quote! { fn k(a: &A, b: B) {} }, "must return `DbResult<DecisionCredentials>`"),
        ];
        for (item, expected) in cases {
            let err = credentials_error(TokenStream2::new(), item).unwrap_or_default();
            assert!(err.contains(expected), "{err}");
        }
    }

    #[test]
    fn credentials_takes_no_arguments() {
        let err = credentials_error(quote! { name = "x" }, quote! { fn k(a: &A, b: B) -> R {} });
        assert_eq!(err.as_deref(), Some("`#[credentials]` takes no arguments"));
    }

    #[test]
    fn a_valid_credentials_function_expands() {
        assert!(credentials_error(TokenStream2::new(), quote! { fn k(a: &A, b: B) -> R {} }).is_none());
    }
}
