//! The recorded agent rows of the original's registry, and what its delegation and swarm tools
//! say of themselves (`fixtures/sb-orchestrate/W8-DEL1/record-agents.ts`).
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::agents::multi::agent_types::{AgentId, AgentInstance, AgentStatus};
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationRequest, DelegationResult, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_orchestrate::agents::multi::agent_registry::AgentRegistry;
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, Delegator, create_delegation_tools,
};
use sb_orchestrate::agents::multi::delegation::swarm_tool::create_swarm_tool;
use sb_replay::{Outcome, object};

fn text(value: &Value, key: &str) -> String {
    value
        .as_object()
        .unwrap()
        .get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

fn number(value: &Value, key: &str) -> f64 {
    match value.as_object().unwrap().get(key) {
        Some(Value::Number(n)) => *n,
        other => panic!("{key}: {other:?}"),
    }
}

fn string(value: &str) -> Value {
    Value::String(value.into())
}

fn status(name: &str) -> AgentStatus {
    match name {
        "active" => AgentStatus::Active,
        "stopped" => AgentStatus::Stopped,
        "budget_exceeded" => AgentStatus::BudgetExceeded,
        other => panic!("status {other}"),
    }
}

fn given(value: &Value) -> AgentInstance {
    AgentInstance {
        id: AgentId::from(text(value, "id")),
        key: text(value, "key"),
        channel_type: ChannelType::from(text(value, "channelType").as_str()),
        chat_id: text(value, "chatId"),
        status: status(&text(value, "status")),
        created_at: number(value, "createdAt"),
        last_activity: number(value, "lastActivity"),
        budget_cap_usd: number(value, "budgetCapUsd"),
        memory_entry_count: number(value, "memoryEntryCount"),
    }
}

fn shown(agent: &AgentInstance) -> Value {
    object([
        ("id", string(agent.id.as_str())),
        ("key", string(&agent.key)),
        ("channelType", string(agent.channel_type.as_str())),
        ("chatId", string(&agent.chat_id)),
        ("status", string(agent.status.as_str())),
        ("createdAt", Value::Number(agent.created_at)),
        ("lastActivity", Value::Number(agent.last_activity)),
        ("budgetCapUsd", Value::Number(agent.budget_cap_usd)),
        ("memoryEntryCount", Value::Number(agent.memory_entry_count)),
    ])
}

async fn registry(ops: &[Value]) -> Value {
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let registry = AgentRegistry::new(db.clone(), handle.clone());
    registry.initialize().unwrap();
    let mut answers = Vec::new();
    for op in ops {
        let op = op.as_array().unwrap();
        let name = op[0].as_str().unwrap().to_string_lossy();
        let word = |i: usize| op[i].as_str().unwrap().to_string_lossy();
        let count = |i: usize| match op[i] {
            Value::Number(n) => n,
            _ => panic!("not a number"),
        };
        let answer = match name.as_str() {
            "upsert" => {
                registry.upsert(&given(&op[1])).unwrap();
                Value::Null
            }
            "getByKey" => registry
                .get_by_key(&word(1))
                .unwrap()
                .map_or(Value::Null, |a| shown(&a)),
            "getById" => registry
                .get_by_id(&word(1))
                .unwrap()
                .map_or(Value::Null, |a| shown(&a)),
            "getAll" => Value::Array(registry.get_all().unwrap().iter().map(shown).collect()),
            "count" => Value::Number(registry.count().unwrap()),
            "updateStatus" => {
                registry
                    .update_status(&AgentId::from(word(1)), status(&word(2)))
                    .unwrap();
                Value::Null
            }
            "updateLastActivity" => {
                registry
                    .update_last_activity(&AgentId::from(word(1)), count(2))
                    .unwrap();
                Value::Null
            }
            "updateMemoryCount" => {
                registry
                    .update_memory_count(&AgentId::from(word(1)), count(2))
                    .unwrap();
                Value::Null
            }
            other => panic!("op {other}"),
        };
        answers.push(answer);
    }
    let query = |sql: &'static str| {
        let rows = db
            .with(&handle, move |c| sb_sqlite::all(c, sql, &[]))
            .unwrap();
        Value::Array(rows.into_iter().map(Value::Object).collect())
    };
    let out = object([
        ("answers", Value::Array(answers)),
        ("rows", query("SELECT * FROM agents ORDER BY id")),
        (
            "schema",
            query("SELECT type, name, sql FROM sqlite_master ORDER BY name"),
        ),
    ]);
    db.close(&handle).unwrap();
    out
}

/// Nothing is delegated here.
struct Idle;

impl Delegator for Idle {
    fn delegate(
        self: Rc<Self>,
        _: DelegationRequest,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        unreachable!()
    }
}

fn tier(name: &str) -> ModelTier {
    match name {
        "cheap" => ModelTier::Cheap,
        "premium" => ModelTier::Premium,
        other => panic!("tier {other}"),
    }
}

fn said(tool: &dyn ITool) -> Value {
    let meta = tool.metadata().unwrap();
    object([
        ("name", string(&tool.name())),
        ("description", string(&tool.description())),
        ("inputSchema", Value::Object(tool.input_schema())),
        (
            "metadata",
            object([
                ("name", string(&meta.name)),
                ("description", string(&meta.description)),
                ("category", string(meta.category.as_str())),
                ("riskLevel", string(meta.risk_level.as_str())),
                ("isReadOnly", Value::Bool(meta.is_read_only)),
                (
                    "requiresConfirmation",
                    Value::Bool(meta.requires_confirmation),
                ),
            ]),
        ),
    ])
}

fn tools(input: &Object) -> Value {
    let types: Vec<DelegationTypeConfig> = input
        .get("types")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|t| DelegationTypeConfig {
            name: text(t, "name"),
            tier: tier(&text(t, "tier")),
            timeout_ms: number(t, "timeoutMs"),
            max_iterations: number(t, "maxIterations"),
            system_prompt: t
                .as_object()
                .unwrap()
                .get("systemPrompt")
                .and_then(Value::as_str)
                .cloned(),
        })
        .collect();
    let bound = |key: &str| match input.get(key) {
        Some(Value::Number(n)) => *n,
        _ => panic!("{key}"),
    };
    let manager: Rc<dyn Delegator> = Rc::new(Idle);
    let parent = DelegationParent::Id(AgentId::from("p".to_owned()));
    let mut out = Vec::new();
    for tool in create_delegation_tools(&types, &manager, &parent, bound("depth"), bound("max")) {
        out.push(said(tool.as_ref()));
    }
    for tool in create_swarm_tool(
        &types,
        &manager,
        &parent,
        bound("depth"),
        bound("max"),
        None,
    ) {
        out.push(said(tool.as_ref()));
    }
    Value::Array(out)
}

#[test]
fn recorded_agents() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-orchestrate/W8-DEL1/agents.json");
    sb_replay::assert_replay(&fixture, |case| {
        let input = case.input.as_object().unwrap().clone();
        if case.op == "tools" {
            return Outcome::Ok(tools(&input));
        }
        let out: Rc<RefCell<Value>> = Rc::new(RefCell::new(Value::Null));
        let kept = out.clone();
        sb_rt::run(async move {
            let ops = input.get("ops").and_then(Value::as_array).unwrap().to_vec();
            let value = registry(&ops).await;
            *kept.borrow_mut() = value;
        })
        .unwrap();
        let value = out.borrow().clone();
        Outcome::Ok(value)
    });
}
