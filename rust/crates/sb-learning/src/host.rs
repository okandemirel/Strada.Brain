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
    let mut bytes = random::<16>();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = hex(&bytes);
    let part = |from, to| hex.get(from..to).unwrap_or_default();
    format!(
        "{}-{}-{}-{}-{}",
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32)
    )
}

#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks {
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<Option<f64>> = const { Cell::new(None) };
        static DRAWN: Cell<Option<u8>> = const { Cell::new(None) };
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
