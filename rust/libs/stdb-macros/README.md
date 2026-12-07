# stdb-macros

Proc-macro backend of [`stdb-services`](https://crates.io/crates/stdb-services),
[`stdb-signal`](https://crates.io/crates/stdb-signal) and [`stdb-decision`](https://crates.io/crates/stdb-decision). Do not depend
on it directly: use `stdb_services::impl_services!`, `#[stdb_signal::route]` and `#[stdb_decision::credentials]`, which
re-export it.
