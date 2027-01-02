//! A stored task keeps a tool call without a name without one, as `JSON.stringify` writes it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::TempDir;
use sb_contracts::agents::providers::provider_core_interface::{
    MessageContent, ToolName, UserContent,
};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::json::Value;
use sb_records::tasks::task_storage::TaskStorage;

#[test]
fn a_stored_call_keeps_the_name_it_had() {
    let dir = TempDir::new();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = TaskStorage::new(db, dir.join("tasks.db")).with_strada_home(dir.join("home"));
    storage.initialize().unwrap();

    let null = Value::Null;
    let seven = Value::Number(7.0);
    let names = [None, Some(&null), Some(&seven)].map(ToolName::of);
    let blocks = names
        .iter()
        .map(|name| MessageContent::ToolUse {
            id: "call_1".into(),
            name: name.clone(),
            input: Value::Object(Default::default()),
        })
        .collect();
    let task = Task {
        estimated_cost_usd: None,
        id: "task-1".to_owned(),
        chat_id: "chat".to_owned(),
        channel_type: "cli".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: "t".into(),
        status: TaskStatus::Pending,
        prompt: "p".into(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: 1.0,
        updated_at: 1.0,
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin: None,
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: Some(UserContent::Blocks(blocks)),
        attachments: None,
        orchestrator: None,
    };
    storage.save(&task).unwrap();

    let loaded = storage.load("task-1").unwrap().unwrap();
    let Some(UserContent::Blocks(blocks)) = loaded.user_content else {
        panic!("no blocks");
    };
    let read: Vec<Value> = blocks
        .iter()
        .map(|block| match block {
            MessageContent::ToolUse { name, .. } => name.value(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(read, [Value::Undefined, null, seven]);
}
