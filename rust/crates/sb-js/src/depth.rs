//! A deep recursion throws a `RangeError` in Node, which callers catch. In Rust it ends the
//! process, so every recursive parser and walker counts its depth.

use crate::error::{JsError, range_error};

pub struct DepthGuard {
    left: usize,
}

impl DepthGuard {
    /// `limit` is the depth at which the original throws at that site.
    pub fn new(limit: usize) -> Self {
        Self { left: limit }
    }

    /// Runs one level of the recursion, or gives the error Node gives.
    pub fn enter<T>(&mut self, level: impl FnOnce(&mut Self) -> T) -> Result<T, JsError> {
        self.enter_costing(1, level)
    }

    /// [`Self::enter`] for recursions that share one stack: the limit is then in a unit the sites
    /// have in common, and `cost` is what one level of this site takes of it.
    pub fn enter_costing<T>(
        &mut self,
        cost: usize,
        level: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, JsError> {
        let Some(left) = self.left.checked_sub(cost) else {
            return Err(range_error("Maximum call stack size exceeded"));
        };
        self.left = left;
        // The limit is Node's and may be more than a thread's own stack holds.
        let out = stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || level(self));
        self.left += cost;
        Ok(out)
    }
}
