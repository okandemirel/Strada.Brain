//! `agents/multi/agent-registry.test.ts`, case for case. The two `delete` cases are not here:
//! `AgentRegistry.delete` is left out of the port (W8-09).
#![allow(clippy::unwrap_used)]

use sb_contracts::agents::multi::agent_types::{
    AgentInstance, AgentStatus, create_agent_id, resolve_agent_key,
};
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_orchestrate::agents::multi::agent_registry::AgentRegistry;
use sb_rt::date_now;

/// The `beforeEach` and `afterEach` around one case.
fn with_registry(case: impl FnOnce(&AgentRegistry) + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let db = sb_sqlite::Db::spawn().unwrap();
        let handle = db.open(":memory:").unwrap();
        let registry = AgentRegistry::new(db.clone(), handle.clone());
        registry.initialize().unwrap();
        case(&registry);
        db.close(&handle).unwrap();
    })
    .unwrap();
}

/// `makeAgent` with no overrides; a case overrides fields with `..agent(chat)`.
fn agent(chat_id: &str) -> AgentInstance {
    let channel_type = ChannelType::from("web");
    AgentInstance {
        id: create_agent_id().unwrap(),
        key: resolve_agent_key(&channel_type, chat_id),
        channel_type,
        chat_id: chat_id.to_owned(),
        status: AgentStatus::Active,
        created_at: date_now(),
        last_activity: date_now(),
        budget_cap_usd: 5.0,
        memory_entry_count: 0.0,
    }
}

#[test]
fn inserts_and_retrieves_by_key() {
    with_registry(|registry| {
        let a = agent("chat-1");
        registry.upsert(&a).unwrap();
        let found = registry.get_by_key(&a.key).unwrap().unwrap();
        assert_eq!(found.id, a.id);
        assert_eq!(found.key, a.key);
        assert_eq!(found.channel_type.as_str(), "web");
        assert_eq!(found.chat_id, "chat-1");
        assert_eq!(found.status.as_str(), "active");
        assert_eq!(found.budget_cap_usd, 5.0);
        assert_eq!(found.memory_entry_count, 0.0);
    });
}

#[test]
fn inserts_and_retrieves_by_id() {
    with_registry(|registry| {
        let a = agent("chat-1");
        registry.upsert(&a).unwrap();
        let found = registry.get_by_id(&a.id).unwrap().unwrap();
        assert_eq!(found.key, a.key);
    });
}

#[test]
fn returns_undefined_for_non_existent_key() {
    with_registry(|registry| {
        assert!(registry.get_by_key("nonexistent").unwrap().is_none());
    });
}

#[test]
fn returns_undefined_for_non_existent_id() {
    with_registry(|registry| {
        assert!(registry.get_by_id("no-such-id").unwrap().is_none());
    });
}

#[test]
fn updates_existing_agent_when_key_matches_status_last_activity_budget_cap_memory_count() {
    with_registry(|registry| {
        let a = agent("chat-1");
        registry.upsert(&a).unwrap();

        // A different id with the same key.
        let updated = AgentInstance {
            id: create_agent_id().unwrap(),
            status: AgentStatus::Stopped,
            budget_cap_usd: 10.0,
            memory_entry_count: 42.0,
            last_activity: date_now() + 1000.0,
            ..a.clone()
        };
        registry.upsert(&updated).unwrap();

        assert_eq!(registry.count().unwrap(), 1.0);
        let found = registry.get_by_key(&a.key).unwrap().unwrap();
        assert_eq!(found.status.as_str(), "stopped");
        assert_eq!(found.budget_cap_usd, 10.0);
        assert_eq!(found.memory_entry_count, 42.0);
        // ON CONFLICT does not update the id.
        assert_eq!(found.id, a.id);
    });
}

#[test]
fn returns_all_agents_ordered_by_created_at() {
    with_registry(|registry| {
        for (chat, created_at) in [("chat-1", 100.0), ("chat-2", 200.0), ("chat-3", 150.0)] {
            let a = AgentInstance {
                created_at,
                ..agent(chat)
            };
            registry.upsert(&a).unwrap();
        }
        let all = registry.get_all().unwrap();
        let created: Vec<f64> = all.iter().map(|a| a.created_at).collect();
        assert_eq!(created, [100.0, 150.0, 200.0]);
    });
}

#[test]
fn returns_empty_array_when_no_agents() {
    with_registry(|registry| {
        assert!(registry.get_all().unwrap().is_empty());
    });
}

#[test]
fn updates_status_field() {
    with_registry(|registry| {
        let a = agent("chat-1");
        registry.upsert(&a).unwrap();
        registry
            .update_status(&a.id, AgentStatus::BudgetExceeded)
            .unwrap();
        let found = registry.get_by_id(&a.id).unwrap().unwrap();
        assert_eq!(found.status.as_str(), "budget_exceeded");
    });
}

#[test]
fn updates_last_activity_timestamp() {
    with_registry(|registry| {
        let a = AgentInstance {
            last_activity: 1000.0,
            ..agent("chat-1")
        };
        registry.upsert(&a).unwrap();
        registry.update_last_activity(&a.id, 9999.0).unwrap();
        let found = registry.get_by_id(&a.id).unwrap().unwrap();
        assert_eq!(found.last_activity, 9999.0);
    });
}

#[test]
fn updates_memory_entry_count() {
    with_registry(|registry| {
        let a = agent("chat-1");
        registry.upsert(&a).unwrap();
        registry.update_memory_count(&a.id, 250.0).unwrap();
        let found = registry.get_by_id(&a.id).unwrap().unwrap();
        assert_eq!(found.memory_entry_count, 250.0);
    });
}

#[test]
fn returns_correct_count() {
    with_registry(|registry| {
        assert_eq!(registry.count().unwrap(), 0.0);
        registry.upsert(&agent("c1")).unwrap();
        assert_eq!(registry.count().unwrap(), 1.0);
        registry.upsert(&agent("c2")).unwrap();
        assert_eq!(registry.count().unwrap(), 2.0);
    });
}
