//! What the original's tests wrap: a directory nobody may write to, and `/proc` on a machine
//! that has none. Per thread, and only with `test-hooks`.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_rt::common::rename::FsError;

thread_local! {
    static UNWRITABLE: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
    static BOOT_STARTS: RefCell<HashMap<u64, String>> = RefCell::default();
}

/// Every write under `root` fails with `code`; `None` ends that.
pub fn set_unwritable(refusal: Option<(&str, &str)>) {
    UNWRITABLE.set(refusal.map(|(root, code)| (root.to_owned(), code.to_owned())));
}

pub(super) fn refusal(syscall: &str, path: &str) -> Result<(), FsError> {
    UNWRITABLE.with_borrow(|unwritable| match unwritable {
        Some((root, code))
            if path == root
                || path.starts_with(&format!(
                    "{}{}",
                    root.trim_end_matches(sb_js::path::SEP),
                    sb_js::path::SEP
                )) =>
        {
            Err(FsError {
                code: code.clone(),
                message: format!("{code}: {syscall} '{path}'"),
            })
        }
        _ => Ok(()),
    })
}

/// The start counted from boot that `pid` reads as; `None` restores the platform's answer.
pub fn set_boot_start(pid: f64, start: Option<&str>) {
    BOOT_STARTS.with_borrow_mut(|starts| match start {
        Some(start) => starts.insert(pid.to_bits(), start.to_owned()),
        None => starts.remove(&pid.to_bits()),
    });
}

pub(super) fn boot_start(pid: f64) -> Option<String> {
    BOOT_STARTS.with_borrow(|starts| starts.get(&pid.to_bits()).cloned())
}
