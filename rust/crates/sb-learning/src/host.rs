//! What the ports of this crate take from the process: the clock and random bytes. Tests may pin
//! them.

use std::cell::RefCell;
use std::rc::Rc;

/// `Date.now()`.
pub(crate) fn date_now() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(now) = test_hooks::pinned_now() {
        return now;
    }
    sb_rt::date_now()
}

/// `randomBytes(N)`.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(bytes) = test_hooks::pinned_bytes() {
        return bytes;
    }
    let mut bytes = [0_u8; N];
    // Without a random source Node does not start.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    bytes
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `randomBytes(N).toString("hex")`.
pub(crate) fn random_hex<const N: usize>() -> String {
    hex(&random::<N>())
}

/// `randomUUID()`.
pub(crate) fn random_uuid() -> String {
    sb_js::uuid_v4(random::<16>())
}

#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks {
    use std::cell::{Cell, RefCell};

    use crate::learning::matching::pattern_matcher::ScopeContext;
    use sb_js::JsString;

    /// What one `findSimilarInstincts` call was given: the text and the scope.
    pub type SimilarCall = (JsString, Option<ScopeContext>);

    thread_local! {
        static NOW: Cell<Option<f64>> = const { Cell::new(None) };
        static DRAWN: Cell<Option<u8>> = const { Cell::new(None) };
        static SIMILAR: RefCell<Option<Vec<SimilarCall>>> = const { RefCell::new(None) };
    }

    /// From here on the matcher calls made on this thread are kept.
    pub fn record_similar_calls() {
        SIMILAR.set(Some(Vec::new()));
    }

    /// The calls kept since [`record_similar_calls`], which ends the keeping.
    pub fn take_similar_calls() -> Vec<SimilarCall> {
        SIMILAR.take().unwrap_or_default()
    }

    pub(crate) fn similar_called(text: &JsString, scope: Option<&ScopeContext>) {
        SIMILAR.with_borrow_mut(|calls| {
            if let Some(calls) = calls {
                calls.push((text.clone(), scope.cloned()));
            }
        });
    }

    /// Holds `Date.now()` of this thread at `now`.
    pub fn set_now(now: Option<f64>) {
        NOW.set(now);
    }

    /// From here on the n-th draw of random bytes on this thread is all `first + n`.
    pub fn count_random_from(first: Option<u8>) {
        DRAWN.set(first);
    }

    pub(super) fn pinned_now() -> Option<f64> {
        NOW.get()
    }

    pub(super) fn pinned_bytes<const N: usize>() -> Option<[u8; N]> {
        DRAWN.get().map(|byte| {
            DRAWN.set(Some(byte.wrapping_add(1)));
            [byte; N]
        })
    }
}

/// `await f()` of an async function whose outcome cannot be cloned: it is started, and the one
/// waiter takes what it settled with.
pub(crate) async fn call<T: 'static>(future: impl Future<Output = T> + 'static) -> T {
    let done = sb_rt::start(async move { Rc::new(RefCell::new(Some(future.await))) }).await;
    // Nothing else holds the task, so the value is still there.
    #[allow(clippy::expect_used)]
    done.take().expect("a task settles once")
}
