//! `channels/web/identity-issue-limiter.ts`: how fast one remote address may be issued new web
//! identities.

use hashlink::LinkedHashMap;

pub const IDENTITY_ISSUE_LIMIT: f64 = 20.0;
pub const IDENTITY_ISSUE_WINDOW_MS: f64 = 10.0 * 60.0 * 1000.0;
const MAX_TRACKED_ADDRESSES: usize = 10_000;

#[derive(Clone, Copy)]
struct Window {
    start: f64,
    count: f64,
}

pub struct IdentityIssueLimiter {
    /// address → its current window. Map order is recency.
    windows: LinkedHashMap<String, Window>,
    limit: f64,
    window_ms: f64,
}

impl Default for IdentityIssueLimiter {
    fn default() -> Self {
        Self::new(IDENTITY_ISSUE_LIMIT, IDENTITY_ISSUE_WINDOW_MS)
    }
}

impl IdentityIssueLimiter {
    pub fn new(limit: f64, window_ms: f64) -> Self {
        Self {
            windows: LinkedHashMap::new(),
            limit,
            window_ms,
        }
    }

    /// Takes one issuance for `address`; false when its window is spent.
    pub fn try_take(&mut self, address: &str, now: f64) -> bool {
        let mut window = match self.windows.remove(address) {
            Some(current) if now - current.start < self.window_ms => current,
            _ => Window {
                start: now,
                count: 0.0,
            },
        };
        let spent = window.count >= self.limit;
        if !spent {
            window.count += 1.0;
        }
        self.windows.insert(address.to_owned(), window);
        while self.windows.len() > MAX_TRACKED_ADDRESSES {
            self.windows.pop_front();
        }
        !spent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_that_is_no_number_is_never_reached() {
        let mut limiter = IdentityIssueLimiter::new(f64::NAN, 10.0);
        assert!((0..30).all(|_| limiter.try_take("a", 0.0)));
    }
}
