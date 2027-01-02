//! The planner's framework-knowledge read over a knowledge database that cannot be read, against
//! what the original recorded.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use sb_codeintel::intelligence::framework::framework_prompt_generator::FrameworkPromptGenerator;
use sb_codeintel::intelligence::framework::framework_store::FrameworkKnowledgeStore;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_goals::goals::decompose::decomposer::{
    DecomposeOptions, DecomposerSettings, GoalDecomposer,
};
use sb_goals::goals::decompose::prompt::DecompositionContext;
use sb_js::JsString;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::{Case, Outcome, TempDir, assert_replay, object};

use super::{LateGenerator, framework_knowledge};

const PLAN: &str = r#"{"nodes":[{"id":"a","task":"add the health module with its service","dependsOn":[],"needsFurtherDecomposition":true},{"id":"b","task":"write play mode tests for health","dependsOn":["a"]}]}"#;
const SUB: &str = r#"{"nodes":[{"id":"c","task":"add the health component","dependsOn":[]},{"id":"d","task":"register the health service","dependsOn":["c"]}]}"#;
const TASK: &str = "Build the health system with its service, its view and its tests, then wire it into the scene and verify it in play mode";

type Order = Rc<RefCell<Vec<&'static str>>>;

struct Stub {
    order: Order,
    calls: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Stub {
    fn name(&self) -> String {
        "stub".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _system: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.order.borrow_mut().push("call");
        let first = self.calls.replace(self.calls.get() + 1) == 0;
        Ok(ProviderResponse {
            text: if first { PLAN } else { SUB }.into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::parse("end_turn").unwrap(),
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

fn run(case: &Case) -> Outcome {
    let knowledge = case.input.as_object().unwrap().get("knowledge").unwrap();
    let knowledge = knowledge.as_str().unwrap().to_string_lossy();
    let dir = TempDir::new().unwrap();
    let archive = TempDir::new().unwrap();
    let path = Path::new(&dir.path()).join("framework.db");
    let db = sb_sqlite::Db::spawn().unwrap();
    let store = FrameworkKnowledgeStore::new(db, &path.to_string_lossy()).unwrap();
    store.initialize().unwrap();
    let store = Rc::new(store);
    let generator = Rc::new(FrameworkPromptGenerator::new(store.clone(), None, None));
    if knowledge == "closed" {
        store.close().unwrap();
    }
    let late: LateGenerator = Rc::new(RefCell::new(Some(Rc::new(RefCell::new(Some(generator))))));

    let order = Order::default();
    let read = framework_knowledge(late);
    let mut context = DecompositionContext::new(1.0);
    let seen = order.clone();
    let reads = Cell::new(0);
    let second = knowledge == "second";
    context.framework_knowledge = Some(Rc::new(move || {
        seen.borrow_mut().push("framework");
        if second && reads.replace(reads.get() + 1) > 0 {
            return Err(AppError::new("the second read failed"));
        }
        read()
    }));
    let seen = order.clone();
    context.project_inventory = Some(Rc::new(move || {
        seen.borrow_mut().push("inventory");
        None
    }));
    let seen = order.clone();
    context.live_provider_count = Some(Rc::new(move || {
        seen.borrow_mut().push("live");
        1.0
    }));

    let provider = Rc::new(Stub {
        order: order.clone(),
        calls: Cell::new(0),
    });
    let env = Rc::new(
        [(
            "STRADA_DECOMPOSITION_FAILURE_DIR".to_owned(),
            archive.path().to_string(),
        )]
        .into_iter()
        .collect(),
    );
    let decomposer = GoalDecomposer::new(
        Some(provider),
        ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        env,
        DecomposerSettings {
            outage_backoff_ms: Vec::new(),
            streaming_enabled: Some(false),
            ..DecomposerSettings::default()
        },
    );
    decomposer.set_decomposition_context(context);
    let planned = sb_rt::run(async move {
        decomposer
            .decompose_proactive("s1".to_owned(), TASK.into(), DecomposeOptions::default())
            .await
            .map(|tree| tree.nodes.iter().count())
            .map_err(|error| error.to_string())
    })
    .unwrap();
    let (nodes, error) = match planned {
        Ok(count) => (sb_replay::number(count as f64), sb_js::json::Value::Null),
        Err(error) => (sb_js::json::Value::Null, error.as_str().into()),
    };
    let order = order.borrow();
    Outcome::Ok(object([
        (
            "order",
            sb_js::json::Value::Array(order.iter().map(|step| (*step).into()).collect()),
        ),
        ("nodes", nodes),
        ("error", error),
    ]))
}

#[test]
fn a_framework_read_that_fails_fails_the_planning_call() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-goals/W12-DATA1/knowledge.json");
    assert_replay(&fixture, run);
}
