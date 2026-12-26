//! What the ports of this crate take from the process: the clock and the ids. Tests may pin them.

/// `Date.now()`.
pub(crate) fn date_now() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(now) = test_hooks::pinned_now() {
        return now;
    }
    sb_rt::date_now()
}

fn random<const N: usize>() -> [u8; N] {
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

/// `randomBytes(4).toString("hex")`.
pub(crate) fn random_hex4() -> String {
    hex(&random::<4>())
}

/// `randomUUID()`.
pub(crate) fn random_uuid() -> String {
    sb_js::uuid_v4(random::<16>())
}

#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks {
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<Option<f64>> = const { Cell::new(None) };
        static BYTE: Cell<Option<u8>> = const { Cell::new(None) };
    }

    /// Holds `Date.now()` of this thread at `now`.
    pub fn set_now(now: Option<f64>) {
        NOW.set(now);
    }

    /// Every random byte of this thread is `byte` from here on.
    pub fn set_random_byte(byte: Option<u8>) {
        BYTE.set(byte);
    }

    pub(super) fn pinned_now() -> Option<f64> {
        NOW.get()
    }

    pub(super) fn pinned_bytes<const N: usize>() -> Option<[u8; N]> {
        BYTE.get().map(|byte| [byte; N])
    }
}
