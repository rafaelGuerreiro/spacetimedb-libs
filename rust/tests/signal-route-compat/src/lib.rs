//! Compile check for `#[route]`: the route is named `ctx`, which the macro also uses for one of its own generated
//! arguments. The wasm build expands the dispatch shim; native builds only check the `Route` coercion.

use stdb_signal::{
    __private::{DbResult, ReducerContext},
    Dispatch,
};

/// Route named like the macro's generated `ctx` argument.
#[stdb_signal::route]
pub fn ctx(ctx: &ReducerContext, dispatch: &Dispatch<'_>) -> DbResult<()> {
    let _ = (dispatch, ctx);
    Ok(())
}
