//! A recursion on outside input, counted: past the depth Node's stack holds, it gives the
//! `RangeError` the original's callers catch. The limits were measured with Node 26.15.0.

use sb_js::{DepthGuard, JsError};

/// Runs one level of `body`, which takes `cost` of the guard that `which` picks out of `state`.
pub(crate) fn deeper<S, T>(
    state: &mut S,
    which: fn(&mut S) -> &mut DepthGuard,
    cost: usize,
    body: impl FnOnce(&mut S) -> Result<T, JsError>,
) -> Result<T, JsError> {
    let mut guard = std::mem::replace(which(state), DepthGuard::new(0));
    let out = guard.enter_costing(cost, |left| {
        std::mem::swap(which(state), left);
        let out = body(state);
        std::mem::swap(which(state), left);
        out
    });
    *which(state) = guard;
    out.and_then(|done| done)
}
