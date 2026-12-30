//! `BootstrapDisposables` of `core/bootstrap-wiring.ts`, as far as the callers below it need it.

use sb_rt::Task;

/// One teardown callback. A callback that returns nothing gives a settled promise, which the
/// teardown awaits as `await undefined` does.
pub type Disposer = Box<dyn FnOnce() -> Task<Result<(), String>>>;

pub trait BootstrapDisposables {
    /// Registers a teardown callback, right after the resource is allocated.
    fn push(&self, name: &'static str, dispose: Disposer);
}
