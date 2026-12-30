//! The verifier against what the original recorded: the reviewer asked, the exact request, the
//! billing and the verdict.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    ProviderCallBilling, ProviderUsageLedger, install_provider_usage_ledger,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::billed_call::ServedUsage;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition, ToolResult, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::supervisor::supervisor_types::{
    FileChange, FileChangeAction, NodeResult, NodeStatus, SupervisorContext,
};
use sb_goals::supervisor::supervisor_types::VerificationVerdict;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_orchestrate::supervisor::supervisor_verification::{
    Candidate, VerifierProviders, create_supervisor_node_verifier,
    parse_supervisor_verification_verdict,
};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::{
    AvailableProvider, PickedProviders,
};
use sb_replay::{Case, Outcome, assert_replay, object};

type Trace = Rc<RefCell<Vec<Value>>>;

fn s(value: &str) -> Value {
    Value::String(value.into())
}

fn text(value: &Value, key: &str) -> Option<JsString> {
    value.get(key).and_then(Value::as_str).cloned()
}

fn plain(value: &Value, key: &str) -> String {
    text(value, key)
        .map(|t| t.to_string_lossy())
        .unwrap_or_default()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

fn names(value: &Value, key: &str) -> Vec<String> {
    list(value, key)
        .iter()
        .map(|v| v.as_str().unwrap().to_string_lossy())
        .collect()
}

fn verdict_value(v: &VerificationVerdict) -> Value {
    let mut out = Object::new();
    out.insert("verdict", s(v.verdict.as_str()));
    if let Some(unanswered) = v.unanswered {
        out.insert("unanswered", s(unanswered.as_str()));
    }
    // Every verdict of the original has the property, `undefined` where the reply named none.
    out.insert(
        "issues",
        v.issues.as_ref().map_or_else(
            || object([("$js", s("undefined"))]),
            |issues| Value::Array(issues.iter().map(|i| Value::String(i.clone())).collect()),
        ),
    );
    out.insert("verifierProvider", s(&v.verifier_provider));
    if let Some(independent) = v.independent {
        out.insert("independent", Value::Bool(independent));
    }
    Value::Object(out)
}

struct Provider {
    name: String,
    reply: JsString,
    fails: Option<String>,
    trace: Trace,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: false,
            structured_streaming: false,
            tool_calling: false,
            vision: false,
            system_prompt: true,
            context_window: None,
            thinking_supported: None,
            structured_output: None,
            reasoning_effort: None,
            first_response_timeout_ms: None,
            special_features: None,
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let messages = messages
            .iter()
            .map(|m| {
                let (role, content) = match m {
                    ConversationMessage::User(m) => ("user", m.content.clone()),
                    _ => panic!("only a user message is sent"),
                };
                let UserContent::Text(content) = content else {
                    panic!("the request is text")
                };
                object([("role", s(role)), ("content", Value::String(content))])
            })
            .collect();
        self.trace.borrow_mut().push(object([
            ("system", Value::String(system_prompt.clone())),
            ("messages", Value::Array(messages)),
        ]));
        if let Some(message) = &self.fails {
            return Err(AppError::new(message.clone()));
        }
        Ok(ProviderResponse {
            text: self.reply.clone(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 3.0,
                output_tokens: 2.0,
                total_tokens: 5.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                cache_read_field: None,
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

struct Manager {
    input: Value,
    trace: Trace,
}

impl Manager {
    fn candidates(&self, key: &str) -> Vec<(String, Option<String>)> {
        list(&self.input, key)
            .iter()
            .map(|c| (plain(c, "name"), Some(plain(c, "defaultModel"))))
            .collect()
    }

    fn build(&self, kind: &str, name: &str, model: Option<&str>) -> Option<Rc<dyn IAIProvider>> {
        self.trace.borrow_mut().push(object([
            ("kind", s(kind)),
            ("name", s(name)),
            ("model", model.map_or(Value::Null, s)),
        ]));
        if names(&self.input, "unbuildable").iter().any(|n| n == name) {
            return None;
        }
        Some(Rc::new(Provider {
            name: name.to_string(),
            reply: text(&self.input, "reply").unwrap(),
            fails: text(&self.input, "fails").map(|f| f.to_string_lossy()),
            trace: self.trace.clone(),
        }))
    }
}

impl PickedProviders for Manager {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self
            .candidates("available")
            .into_iter()
            .map(|(name, default_model)| AvailableProvider {
                name,
                default_model,
            })
            .collect())
    }
}

impl VerifierProviders for Manager {
    fn list_execution_candidates(
        &self,
        _identity_key: Option<&str>,
    ) -> Option<Result<Vec<Candidate>, AppError>> {
        matches!(self.input.get("executionCandidates"), Some(Value::Array(_)))
            .then(|| Ok(self.candidates("executionCandidates")))
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(self.build("chain", name, model))
    }

    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Option<Result<Option<Rc<dyn IAIProvider>>, AppError>> {
        matches!(self.input.get("primary"), Some(Value::Bool(true)))
            .then(|| Ok(self.build("primary", name, model)))
    }

    fn allows_provider(&self, name: &str) -> Option<bool> {
        Some(!names(&self.input, "refused").iter().any(|n| n == name))
    }
}

struct Ledger(Trace);

impl ProviderUsageLedger for Ledger {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        let mut usage = Object::new();
        usage.insert("inputTokens", served.usage.input_tokens);
        usage.insert("outputTokens", served.usage.output_tokens);
        usage.insert("totalTokens", served.usage.total_tokens);
        let mut out = Object::new();
        out.insert("provider", s(&served.provider));
        if let Some(model) = &served.model {
            out.insert("model", s(model));
        }
        out.insert("usage", Value::Object(usage));
        self.0.borrow_mut().push(object([
            ("purpose", s(billing.purpose())),
            ("served", Value::Object(out)),
        ]));
        Ok(())
    }
}

fn node_of(value: &Value) -> NodeResult {
    NodeResult {
        node_id: plain(value, "nodeId"),
        status: NodeStatus::Ok,
        output: text(value, "output").unwrap(),
        blocked_reason: None,
        artifacts: list(value, "artifacts")
            .iter()
            .map(|a| FileChange {
                path: plain(a, "path"),
                action: FileChangeAction::parse(&plain(a, "action")).unwrap(),
            })
            .collect(),
        tool_results: list(value, "toolResults")
            .iter()
            .map(|t| ToolResult {
                tool_call_id: t.get("toolCallId").cloned().unwrap(),
                content: text(t, "content").unwrap(),
                is_error: Some(matches!(t.get("isError"), Some(Value::Bool(true)))),
                metadata: None,
            })
            .collect(),
        provider: plain(value, "provider"),
        model: plain(value, "model"),
        cost: 0.1,
        duration: 5.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}

fn run_case(case: &Case) -> Outcome {
    let input = case.input.clone();
    if case.op == "parse" {
        let response = text(&input, "text");
        let verdict =
            parse_supervisor_verification_verdict(response.as_ref(), &plain(&input, "provider"));
        return Outcome::Ok(verdict_value(&verdict));
    }
    sb_rt::run(async move {
        let trace: Trace = Rc::default();
        let usage: Trace = Rc::default();
        install_provider_usage_ledger(Some(Rc::new(Ledger(usage.clone()))));
        let health = ProviderHealthRegistry::new(Default::default(), Default::default());
        for name in names(&input, "dead") {
            for _ in 0..2 {
                health.record_failure(&name, "quota exhausted: 429 insufficient balance");
            }
        }
        let manager = Rc::new(Manager {
            input: input.clone(),
            trace: trace.clone(),
        });
        let verify = create_supervisor_node_verifier(manager, health, Some(false));
        let mut context = SupervisorContext {
            envelope: Default::default(),
            signal: None,
            planning_prompt: None,
            goal_tree: None,
            on_goal_decomposed: None,
            on_planning_usage: None,
            report_update: None,
            on_liveness: None,
            run_budget: None,
            node_budget: None,
        };
        context.envelope.chat_id = "chat".into();
        let verdict = verify(node_of(input.get("node").unwrap()), context).await;
        install_provider_usage_ledger(None);
        match verdict {
            Ok(verdict) => Outcome::Ok(object([
                ("verdict", verdict_value(&verdict)),
                ("trace", Value::Array(trace.take())),
                ("usage", Value::Array(usage.take())),
            ])),
            Err(error) => Outcome::error(error.name, error.message),
        }
    })
    .unwrap()
}

#[test]
fn the_verifier_is_as_recorded() {
    let path = std::env::var_os("SB_HELD_OUT").map_or_else(
        || {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-orchestrate/W8-SUP1/verify.json")
        },
        std::path::PathBuf::from,
    );
    assert_replay(&path, run_case);
}
