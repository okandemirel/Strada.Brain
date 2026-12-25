//! `crypto.randomUUID()` and `randomBytes`, with a switch for the tests.

#[cfg(any(test, feature = "test-hooks"))]
use std::cell::RefCell;

#[cfg(any(test, feature = "test-hooks"))]
type Source = Box<dyn FnMut(&mut [u8])>;

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static SOURCE: RefCell<Option<Source>> = const { RefCell::new(None) };
}

/// Where the random bytes of this thread come from, until [`reset_random_source`].
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_random_source(source: impl FnMut(&mut [u8]) + 'static) {
    SOURCE.with(|s| *s.borrow_mut() = Some(Box::new(source)));
}

#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_random_source() {
    SOURCE.with(|s| *s.borrow_mut() = None);
}

pub(crate) fn random_bytes(out: &mut [u8]) -> Result<(), getrandom::Error> {
    #[cfg(any(test, feature = "test-hooks"))]
    {
        let taken = SOURCE.with(|s| {
            s.borrow_mut()
                .as_mut()
                .map(|source| source(out))
                .is_some()
        });
        if taken {
            return Ok(());
        }
    }
    getrandom::fill(out)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A version 4 UUID.
pub(crate) fn random_uuid() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 16];
    random_bytes(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let text = hex(&bytes);
    let part = |from: usize, to: usize| text.get(from..to).unwrap_or_default();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32)
    ))
}
