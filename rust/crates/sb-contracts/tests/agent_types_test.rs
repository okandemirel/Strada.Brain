//! `src/agents/multi/agent-types.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::agents::multi::agent_types::{
    AgentBudgetEvent, AgentConfig, AgentInstance, AgentLifecycleEvent, AgentStatus,
    create_agent_id, resolve_agent_key,
};
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::types::index::now;

#[test]
fn returns_a_uuid_string() {
    let id = create_agent_id().unwrap();
    let parts: Vec<&str> = id.split('-').collect();
    let lengths: Vec<usize> = parts.iter().map(|p| sb_js::len16(p)).collect();
    assert_eq!(lengths, [8, 4, 4, 4, 12]);
    assert!(
        parts
            .concat()
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
}

#[test]
fn returns_unique_ids_on_successive_calls() {
    assert_ne!(create_agent_id().unwrap(), create_agent_id().unwrap());
}

#[test]
fn creates_channel_type_chat_id_composite_key() {
    assert_eq!(
        resolve_agent_key(&ChannelType::Web, "chat-123"),
        "web:chat-123"
    );
    assert_eq!(
        resolve_agent_key(&ChannelType::Telegram, "456"),
        "telegram:456"
    );
}

#[test]
fn agent_status_accepts_all_valid_values() {
    let statuses: Vec<&str> = AgentStatus::ALL.iter().map(|s| s.as_str()).collect();
    assert_eq!(
        statuses,
        ["active", "stopped", "budget_exceeded", "evicted"]
    );
}

#[test]
fn agent_config_has_all_required_fields() {
    let config = AgentConfig {
        enabled: false,
        default_budget_usd: 5.0,
        max_concurrent: 3.0,
        idle_timeout_ms: 3_600_000.0,
        max_memory_entries: 5000.0,
    };
    assert!(!config.enabled);
    assert_eq!(config.default_budget_usd, 5.0);
    assert_eq!(config.max_concurrent, 3.0);
    assert_eq!(config.idle_timeout_ms, 3_600_000.0);
    assert_eq!(config.max_memory_entries, 5000.0);
}

#[test]
fn agent_instance_has_all_required_fields() {
    let id = create_agent_id().unwrap();
    let agent = AgentInstance {
        id: id.clone(),
        key: "web:chat-1".to_owned(),
        channel_type: ChannelType::Web,
        chat_id: "chat-1".to_owned(),
        status: AgentStatus::Active,
        created_at: now(),
        last_activity: now(),
        budget_cap_usd: 5.0,
        memory_entry_count: 0.0,
    };
    assert_eq!(agent.id, id);
    assert_eq!(agent.key, "web:chat-1");
}

fn lifecycle() -> AgentLifecycleEvent {
    AgentLifecycleEvent {
        agent_id: create_agent_id().unwrap(),
        key: "web:chat-1".to_owned(),
        channel_type: ChannelType::Web,
        chat_id: "chat-1".to_owned(),
        timestamp: now(),
    }
}

#[test]
fn agent_lifecycle_event_has_required_fields() {
    let event = lifecycle();
    assert!(!event.agent_id.is_empty());
    assert!(event.timestamp > 0.0);
}

#[test]
fn agent_budget_event_extends_lifecycle_with_budget_fields() {
    let event = AgentBudgetEvent {
        lifecycle: lifecycle(),
        used_usd: 2.5,
        cap_usd: 5.0,
        pct: 0.5,
    };
    assert_eq!(event.used_usd, 2.5);
    assert_eq!(event.cap_usd, 5.0);
    assert_eq!(event.pct, 0.5);
}
