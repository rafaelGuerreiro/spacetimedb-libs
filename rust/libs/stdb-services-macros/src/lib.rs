//! Proc-macro backend of `stdb-services`. Depend on `stdb-services` instead of this crate.

use proc_macro::TokenStream;
use proc_macro2::{Ident, TokenStream as TokenStream2, TokenTree};
use quote::{format_ident, quote};
use syn::{
    Result, Token,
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
        // `$crate` is not a valid `syn` path, so it is carried through as a raw token.
        let krate: TokenTree = input.parse()?;
        input.parse::<Token![,]>()?;
        let services: Ident = input.parse()?;
        input.parse::<Token![,]>()?;
        let link_fn: Ident = input.parse()?;
        input.parse::<Option<Token![,]>>()?;
        Ok(Self {
            krate: krate.into(),
            services,
            link_fn,
        })
    }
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
    let link_trait = format_ident!("{}Ext", services);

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
