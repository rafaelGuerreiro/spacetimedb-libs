//! Declares a services struct and the context extension trait that builds it.

#[doc(hidden)]
pub use spacetimedb;
#[doc(hidden)]
pub use stdb_services_macros::impl_services_expand;

/// Declares the services struct `$services`, the accessor `$link_fn` that builds it from a reducer context, and the
/// extension trait that carries the accessor. The trait is named `$services` followed by `Ext`.
///
/// ```
/// stdb_services::impl_services!(BillingServices, billing);
///
/// impl BillingServices<'_> {
///     pub fn module_name(&self) -> &'static str {
///         "billing"
///     }
/// }
///
/// fn link(ctx: &spacetimedb::ReducerContext) -> &'static str {
///     use BillingServicesExt as _;
///     ctx.billing().module_name()
/// }
/// ```
///
/// A call without exactly the two identifiers is a compile error:
///
/// ```compile_fail
/// stdb_services::impl_services!(BillingServices);
/// ```
///
/// Names forwarded by an outer macro as `$crate` are rejected with a diagnostic on the offending token:
///
/// ```compile_fail
/// macro_rules! forward {
///     () => {
///         stdb_services::impl_services!($crate, billing);
///     };
/// }
/// forward!();
/// ```
#[macro_export]
macro_rules! impl_services {
    ($services:ident, $link_fn:ident $(,)?) => {
        $crate::impl_services_expand!($crate, $services, $link_fn);
    };
    ($($args:tt)*) => {
        ::core::compile_error!(
            "impl_services! takes a services name and an accessor name, e.g. impl_services!(BillingServices, billing)"
        );
    };
}

#[cfg(test)]
mod tests {
    use spacetimedb::{Identity, ReducerContext, Timestamp};

    mod billing {
        crate::impl_services!(BillingServices, billing);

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
        crate::impl_services!(Services, services);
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
