pub mod local_model_runner;
pub(crate) mod machine;
pub mod model_catalog;
pub mod weights_lock;

pub use machine::{set_env, with_var};

/// What tests put in place of the machine.
#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks {
    pub use super::machine::{set_env, set_random};
}
