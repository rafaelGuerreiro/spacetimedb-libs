//! Proc-macro backend of `stdb-services`. Depend on `stdb-services` instead of this crate.

use proc_macro::TokenStream;
use proc_macro2::{Ident, Span, TokenStream as TokenStream2, TokenTree};
use quote::quote;
use syn::{
    Result, Token,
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
}
