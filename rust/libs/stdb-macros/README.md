# stdb-macros

Proc-macro backend of [`stdb-services`](https://crates.io/crates/stdb-services) and
[`stdb-signal`](https://crates.io/crates/stdb-signal). Do not depend on it directly: use `stdb_services::impl_services!`
and `#[stdb_signal::route]`, which re-export it.
