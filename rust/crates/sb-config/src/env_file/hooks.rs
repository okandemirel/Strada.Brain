//! What a test of a lock's takeover wraps: the moment right after a rename, which leaves the
//! renamed path vacant. Per thread, and only with `test-hooks`.

use std::cell::RefCell;

type Once = (String, Box<dyn FnOnce()>);

thread_local! {
    static AFTER_RENAME: RefCell<Option<Once>> = const { RefCell::new(None) };
}

/// Runs `run` once, right after the next rename of `from` on this thread.
pub fn after_next_rename(from: &str, run: impl FnOnce() + 'static) {
    AFTER_RENAME.set(Some((from.to_owned(), Box::new(run))));
}

/// Forgets what was not run.
pub fn clear() {
    AFTER_RENAME.set(None);
}

pub(super) fn renamed(from: &str) {
    let due = AFTER_RENAME.with_borrow_mut(|hook| hook.take_if(|(path, _)| path == from));
    if let Some((_, run)) = due {
        run();
    }
}
