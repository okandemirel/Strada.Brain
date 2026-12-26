//! `new ConsensusManager()` before `createLogger()`: a binary of its own, since the logger is the
//! process's.

use sb_kernel::agent_core::routing::consensus_manager::{ConsensusConfig, ConsensusManager};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};

#[test]
fn a_consensus_manager_needs_the_logger() {
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let refused = ConsensusManager::new(ConsensusConfig::default(), health).err();
    assert_eq!(
        refused.map(|error| error.to_string()).as_deref(),
        Some("Logger not initialized. Call createLogger() first.")
    );
}
