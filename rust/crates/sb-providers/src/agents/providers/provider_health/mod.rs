//! `agents/providers/provider-health.ts`: runtime health per provider.
//!
//! The registry is a value: a clone is another handle on the same one. The failure log is the
//! process's, as the original's static is.

mod error_classification;
mod events;
mod policy;
mod queries;
mod seat_identity;
mod state_machine;
mod store;
mod thinking_suppression;

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::Value;
use sb_log::runtime_paths::{Env, LiveEnv};

pub use events::{CredentialBenchEvent, CredentialBenchListener};
pub use policy::{PartialHealthConfig, ProviderHealthConfig};
pub use sb_contracts::agents::providers::provider_health::ProviderHealthStatus;
pub use state_machine::SuccessKind;
pub use store::ProviderHealthEntry;

use crate::agents::providers::ordered::Map;
use crate::agents::providers::provider_identity::provider_record_key;

#[derive(Default)]
struct State {
    entries: Map<String, Value>,
    down_episodes: Map<String, f64>,
    thinking_disabled: Vec<Value>,
    thinking_re_enable_counters: Vec<(Value, Value)>,
    persist_path: Option<String>,
    /// What each seat is configured to call now.
    seat_identities: Map<String, String>,
}

struct Inner {
    config: ProviderHealthConfig,
    env: LiveEnv,
    state: RefCell<State>,
    listeners: events::Listeners,
}

#[derive(Clone)]
pub struct ProviderHealthRegistry(Rc<Inner>);

impl ProviderHealthRegistry {
    /// `new ProviderHealthRegistry(config)`; `env` stands for `process.env`.
    pub fn new(config: PartialHealthConfig, env: Env) -> Self {
        Self::with_live_env(config, env.into())
    }

    pub fn with_live_env(config: PartialHealthConfig, env: LiveEnv) -> Self {
        let config = policy::resolve(config, &env.now());
        Self(Rc::new(Inner {
            config,
            env,
            state: RefCell::default(),
            listeners: events::Listeners::default(),
        }))
    }

    /// One provider, one name.
    fn norm(&self, name: &str) -> String {
        provider_record_key(name)
    }
}
