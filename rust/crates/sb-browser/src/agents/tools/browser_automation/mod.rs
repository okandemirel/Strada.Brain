//! `agents/tools/browser-automation.ts`, split by responsibility.

mod actions;
mod cookies;
mod credentials;
mod error;
mod fetch_body;
mod host;
mod js_value;
mod navigation;
mod policy;
#[cfg(test)]
mod pure_tests;
mod session;
#[cfg(any(test, feature = "test-hooks"))]
mod test_hooks;
mod tool;

pub use cookies::*;
pub use credentials::*;
pub use error::*;
pub use fetch_body::*;
pub use host::*;
pub use js_value::*;
pub use policy::*;
pub use session::browser_session_key;
#[cfg(any(test, feature = "test-hooks"))]
pub use test_hooks::InjectedSession;
pub use tool::*;
