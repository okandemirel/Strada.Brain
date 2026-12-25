//! `agents/multi/agent-types.ts`.

use crate::channels::channel_messages_interface::ChannelType;
use crate::str_union::str_union;

pub use crate::config::subsystem_config_types::AgentConfig;

/// Branded in the source; a brand has no run-time value.
pub type AgentId = String;

str_union!(AgentStatus {
    Active = "active",
    Stopped = "stopped",
    BudgetExceeded = "budget_exceeded",
    Evicted = "evicted",
});

/// Runtime agent instance state (persisted to SQLite).
#[derive(Clone, Debug, PartialEq)]
pub struct AgentInstance {
    pub id: AgentId,
    /// Composite key: `channelType:stableConversationId`.
    pub key: String,
    pub channel_type: ChannelType,
    pub chat_id: String,
    pub status: AgentStatus,
    pub created_at: f64,
    pub last_activity: f64,
    pub budget_cap_usd: f64,
    pub memory_entry_count: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentLifecycleEvent {
    pub agent_id: AgentId,
    pub key: String,
    pub channel_type: ChannelType,
    pub chat_id: String,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentBudgetEvent {
    pub lifecycle: AgentLifecycleEvent,
    pub used_usd: f64,
    pub cap_usd: f64,
    pub pct: f64,
}

/// `randomUUID()`.
pub fn create_agent_id() -> Result<AgentId, getrandom::Error> {
    let mut b = [0_u8; 16];
    getrandom::fill(&mut b)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let part = |from: usize, to: usize| hex.get(from..to).unwrap_or_default();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32)
    ))
}

/// The composite key for a channel and a stable conversation identity.
pub fn resolve_agent_key(channel_type: &ChannelType, conversation_id: &str) -> String {
    format!("{channel_type}:{conversation_id}")
}
