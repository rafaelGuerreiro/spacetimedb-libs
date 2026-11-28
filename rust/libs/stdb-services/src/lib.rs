//! Declares a services struct and the context extension trait that builds it.

#[doc(hidden)]
pub use spacetimedb;

/// Declares the extension trait `$link_trait` whose `$link_fn` builds `$services` from a reducer context.
#[macro_export]
macro_rules! impl_services {
    ($services:ident, $link_trait:ident, $link_fn:ident) => {
        pub trait $link_trait {
            fn $link_fn(&self) -> $services<'_>;
        }

        impl $link_trait for $crate::spacetimedb::ReducerContext {
            fn $link_fn(&self) -> $services<'_> {
                $services { ctx: self }
            }
        }

        pub struct $services<'a> {
            ctx: &'a $crate::spacetimedb::ReducerContext,
        }

        impl ::std::ops::Deref for $services<'_> {
            type Target = $crate::spacetimedb::ReducerContext;

            fn deref(&self) -> &Self::Target {
                self.ctx
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use spacetimedb::{Identity, ReducerContext, Timestamp};

    mod billing {
        crate::impl_services!(BillingServices, BillingServicesExt, billing);

        impl BillingServices<'_> {
            pub fn module_identity(&self) -> spacetimedb::Identity {
                self.database_identity()
            }

            pub fn now(&self) -> spacetimedb::Timestamp {
                self.timestamp
            }
        }
    }

    mod empty {
        crate::impl_services!(Services, ServicesExt, services);
    }

    use billing::BillingServicesExt;
    use empty::ServicesExt;

    fn link_and_call(ctx: &ReducerContext) -> (Identity, Timestamp) {
        let services = ctx.billing();
        (services.module_identity(), services.now())
    }

    fn deref_reaches_context(ctx: &ReducerContext) -> Identity {
        let services = ctx.services();
        let derefed: &ReducerContext = &services;
        derefed.sender()
    }

    #[test]
    fn expansion_compiles_and_links_services_to_the_context() {
        let _link: fn(&ReducerContext) -> (Identity, Timestamp) = link_and_call;
        let _deref: fn(&ReducerContext) -> Identity = deref_reaches_context;
    }
}
