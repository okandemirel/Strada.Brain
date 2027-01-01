//! Arguments that are not an object, replayed against the original
//! (`fixtures/sb-agent/W8-AGT3/follow-up.ts`): the judge of a chat's writes, a synthesized
//! chain (its plan, its run, and both through the orchestrator), and the offsets of a read the
//! vault serves.

#![allow(clippy::unwrap_used)]

mod ag2_gates_support;
mod common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use ag2_gates_support::{Host, Mock, call, execute, host_with, mode, ok, run};
use sb_agent::agents::orchestrator::WorkerToolMetadata;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::ChainResilienceConfig;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::core::tool_registry_types::ToolMetadata;
use sb_contracts::learning::chains::chain_types::{
    ChainMetadata, ChainMetadataV2, ChainStepMapping, ChainStepNode, CompositeMetadata,
    ParameterSource,
};
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultFileKind, VaultFileLang, VaultKind, VaultQuery, VaultQueryResult,
    VaultStats, VaultSymbol, VaultSyncResult, VaultUpdate,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::chains::tool::{
    AnyChainMetadata, CompositeTool, CompositeToolMetadata, ToolRegistry,
};
use sb_replay::{Case, Outcome, TempDir};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::Emit;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionMode;
use sb_verify::agents::autonomy::batch_write_gate::ChainDispatchTool;

const SOURCE: &str = "one\ntwo\nthree\nfour\nfive";

type Trace = Rc<RefCell<Vec<Value>>>;

fn entry(parts: Vec<Value>) -> Value {
    Value::Array(parts)
}

fn tool(name: &str, trace: &Trace) -> Rc<Mock> {
    let trace = Rc::clone(trace);
    let named = name.to_owned();
    Mock::new(
        name,
        Rc::new(move |input, _| {
            trace.borrow_mut().push(entry(vec![
                "ran".into(),
                named.as_str().into(),
                Value::Object(input),
            ]));
            let content = format!("{named} ran");
            Box::pin(std::future::ready(ok(&content)))
        }),
    )
}

#[derive(Clone, Default)]
struct Registry(Vec<Rc<Mock>>);

impl ToolRegistry for Registry {
    fn has(&self, _: &JsString) -> bool {
        true
    }
    fn get(&self, _: &JsString) -> Option<Rc<dyn ITool>> {
        None
    }
    fn get_metadata(&self, _: &JsString) -> Option<ToolMetadata> {
        None
    }
    fn register_or_update(&self, _: Rc<dyn ITool>, _: CompositeMetadata) -> Result<(), AppError> {
        Ok(())
    }
    fn unregister(&self, _: &JsString) -> bool {
        false
    }
    fn execute(
        &self,
        name: &JsString,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        let name = name.to_string_lossy();
        let tool: Rc<dyn ITool> = self.0.iter().find(|t| t.name == name).unwrap().clone();
        Box::pin(async move { tool.execute(input, context).await })
    }
}

struct Events(Trace);

impl Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        if let LearningEvent::ChainExecuted(event) = event {
            self.0.borrow_mut().push(entry(vec![
                "event".into(),
                "chain:executed".into(),
                event.success.into(),
            ]));
        }
    }
}

struct Vault {
    root: String,
    mtime_ms: f64,
    size: f64,
}

#[async_trait::async_trait(?Send)]
impl IVault for Vault {
    fn id(&self) -> String {
        "vault-1".to_owned()
    }
    fn kind(&self) -> VaultKind {
        VaultKind::UnityProject
    }
    fn root_path(&self) -> String {
        self.root.clone()
    }
    async fn init(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        Err(AppError::new("unused"))
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        Err(AppError::new("unused"))
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        Err(AppError::new("unused"))
    }
    async fn dispose(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(vec![VaultFile {
            path: "src/a.ts".to_owned(),
            blob_hash: String::new(),
            mtime_ms: self.mtime_ms,
            size: self.size,
            lang: VaultFileLang::Csharp,
            kind: VaultFileKind::Source,
            indexed_at: 0.0,
        }])
    }
    async fn read_file(&self, _: &str) -> Result<String, AppError> {
        Ok(SOURCE.to_owned())
    }
    fn find_symbols_by_name<'a>(
        &'a self,
        _: &'a str,
        _: Option<f64>,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultSymbol>, AppError>>> {
        Some(Box::pin(async { Ok(Vec::new()) }))
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| {}))
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a JsString {
    match value.get(key) {
        Some(Value::String(s)) => s,
        other => panic!("{key}: {other:?}"),
    }
}

fn mapping(value: &Value) -> ChainStepMapping {
    let source = text(value, "source").to_string_lossy();
    ChainStepMapping {
        step_index: value.get("stepIndex").and_then(Value::as_number).unwrap(),
        parameter_name: text(value, "parameterName").clone(),
        source: match source.as_str() {
            "userInput" => ParameterSource::UserInput,
            "previousOutput" => ParameterSource::PreviousOutput,
            _ => ParameterSource::Constant,
        },
        source_key: value
            .get("sourceKey")
            .map(|_| text(value, "sourceKey").clone()),
        default_value: value.get("defaultValue").cloned(),
    }
}

/// `call(orch, name, input, mode)` of the script.
async fn answered(host: &Host, trace: &Trace, name: &str, input: Value, mode_name: &str) -> Value {
    let mode_of = match mode_name {
        "background" => ToolExecutionMode::Background,
        _ => ToolExecutionMode::Interactive,
    };
    let mut results = execute(
        &host.orch,
        "chat1",
        vec![call("tc1", name, input)],
        mode(mode_of),
    )
    .await;
    let result = results.remove(0);
    let mut traced: Vec<Value> = host
        .confirmer
        .asked
        .borrow()
        .iter()
        .map(|asked| {
            entry(vec![
                "asked".into(),
                Value::String(asked.question.clone()),
                asked
                    .details
                    .clone()
                    .map_or(Value::Undefined, Value::String),
            ])
        })
        .collect();
    traced.append(&mut trace.borrow_mut());
    let mut out = Object::new();
    out.insert("content", Value::String(result.content.clone()));
    out.insert("isError", Value::from(result.is_error == Some(true)));
    out.insert("trace", Value::Array(traced));
    Value::Object(out)
}

fn project() -> (TempDir, String) {
    let dir = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(dir.path()).unwrap();
    let project = format!("{}/project", root.to_str().unwrap());
    std::fs::create_dir_all(format!("{project}/src")).unwrap();
    std::fs::write(format!("{project}/src/a.ts"), SOURCE).unwrap();
    (dir, project)
}

/// `chain(shape, mappings)` of the script.
fn composite(shape: &str, mappings: &Value, steps: &[Rc<Mock>], trace: &Trace) -> CompositeTool {
    let tool_sequence: Vec<JsString> = vec!["step_one".into(), "step_two".into()];
    let mappings: Vec<ChainStepMapping> =
        mappings.as_array().unwrap().iter().map(mapping).collect();
    let node = |id: &str, tool: &str, depends_on: Vec<JsString>| ChainStepNode {
        step_id: id.into(),
        tool_name: tool.into(),
        depends_on,
        reversible: false,
        compensating_action: None,
    };
    let chain_metadata = if shape == "v1" {
        AnyChainMetadata::V1(Rc::new(ChainMetadata {
            tool_sequence,
            parameter_mappings: mappings,
            success_rate: 1.0,
            occurrences: 3.0,
            source_trajectory_ids: None,
            description: None,
        }))
    } else {
        let after: Vec<JsString> = if shape == "v2" {
            vec!["s0".into()]
        } else {
            Vec::new()
        };
        AnyChainMetadata::V2(Rc::new(ChainMetadataV2 {
            tool_sequence,
            steps: vec![
                node("s0", "step_one", Vec::new()),
                node("s1", "step_two", after),
            ],
            parameter_mappings: mappings,
            is_fully_reversible: false,
            success_rate: 1.0,
            occurrences: 3.0,
            source_trajectory_ids: None,
            description: None,
        }))
    };
    CompositeTool::new(
        CompositeToolMetadata {
            name: "read_both".into(),
            description: "read_both".into(),
            input_schema: Object::new(),
            chain_metadata,
            resilience_config: Some(ChainResilienceConfig {
                rollback_enabled: false,
                parallel_enabled: shape == "dag",
                max_parallel_branches: 4.0,
                compensation_timeout_ms: 5000.0,
            }),
        },
        Rc::new(Registry(steps.to_vec())),
        Rc::new(Events(Rc::clone(trace))),
    )
}

/// `chain(shape, mappings).plannedOperations(input)`, or its run.
async fn chain_itself(case: &Case) -> Outcome {
    let trace: Trace = Rc::default();
    let given = &case.input;
    let steps = [tool("step_one", &trace), tool("step_two", &trace)];
    let shape = text(given, "shape").to_string_lossy();
    let chain = composite(&shape, given.get("mappings").unwrap(), &steps, &trace);
    let input = given.get("input").cloned().unwrap();
    if case.op == "plan" {
        return match chain.planned_operations(&input) {
            Err(error) => Outcome::error(error.name, error.message),
            Ok(operations) => Outcome::ok(Value::Array(
                operations
                    .into_iter()
                    .map(|op| {
                        let mut out = Object::new();
                        out.insert("tool", Value::from(op.tool.as_str()));
                        out.insert("input", Value::Object(op.input));
                        let unresolved = op.unresolved.iter().map(|k| Value::from(k.as_str()));
                        out.insert("unresolved", Value::Array(unresolved.collect()));
                        Value::Object(out)
                    })
                    .collect(),
            )),
        };
    }
    let context = ToolContext::default();
    let ran = sb_rt::start(async move { chain.execute_given(input, context).await }).await;
    let mut out = Object::new();
    match ran {
        Err(error) => {
            out.insert("thrown", Value::from(error.message.as_str()));
        }
        Ok(result) => {
            out.insert("content", Value::String(result.content.clone()));
            out.insert("isError", Value::from(result.is_error == Some(true)));
        }
    }
    out.insert("trace", Value::Array(trace.borrow().clone()));
    Outcome::ok(Value::Object(out))
}

async fn replayed(case: &Case) -> Value {
    let (_dir, project) = project();
    let trace: Trace = Rc::default();
    let given = &case.input;
    match case.op.as_str() {
        "write" => {
            let name = text(given, "name").to_string_lossy();
            let held = vec![tool(&name, &trace) as Rc<dyn ITool>];
            let host = host_with(held, &project, |o| o.require_confirmation = true);
            let input = given.get("input").cloned().unwrap();
            let mode_name = text(given, "mode").to_string_lossy();
            answered(&host, &trace, &name, input, &mode_name).await
        }
        "chain" => {
            let writes = given.get("writes").and_then(Value::as_bool).unwrap();
            let steps = [tool("step_one", &trace), tool("step_two", &trace)];
            let composite = Rc::new(CompositeTool::new(
                CompositeToolMetadata {
                    name: "read_both".into(),
                    description: "read_both".into(),
                    input_schema: Object::new(),
                    chain_metadata: AnyChainMetadata::V1(Rc::new(ChainMetadata {
                        tool_sequence: vec!["step_one".into(), "step_two".into()],
                        parameter_mappings: given
                            .get("mappings")
                            .and_then(Value::as_array)
                            .unwrap()
                            .iter()
                            .map(mapping)
                            .collect(),
                        success_rate: 1.0,
                        occurrences: 3.0,
                        source_trajectory_ids: None,
                        description: None,
                    })),
                    resilience_config: None,
                },
                Rc::new(Registry(steps.to_vec())),
                Rc::new(Events(Rc::clone(&trace))),
            ));
            // The tools declare `readOnly`, which is what the registry would tell the host.
            let held = steps.iter().map(|t| t.clone() as Rc<dyn ITool>).collect();
            let host = host_with(held, &project, |o| o.require_confirmation = true);
            let metadata = WorkerToolMetadata {
                read_only: Some(!writes),
                control_plane_only: Some(false),
                requires_bridge: Some(false),
                ..WorkerToolMetadata::default()
            };
            host.orch.add_tool(composite, Some(metadata)).unwrap();
            let input = given.get("input").cloned().unwrap();
            let mode_name = text(given, "mode").to_string_lossy();
            answered(&host, &trace, "read_both", input, &mode_name).await
        }
        _ => {
            let metadata = std::fs::metadata(format!("{project}/src/a.ts")).unwrap();
            let modified = metadata
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap();
            let registry = VaultRegistry::new();
            registry
                .register(
                    Rc::new(Vault {
                        root: project.clone(),
                        mtime_ms: modified.as_secs_f64() * 1000.0,
                        size: metadata.len() as f64,
                    }),
                    None,
                )
                .unwrap();
            let held = vec![tool("file_read", &trace) as Rc<dyn ITool>];
            let host = host_with(held, &project, |o| {
                o.require_confirmation = true;
                o.vault_registry = Some(registry);
            });
            answered(&host, &trace, "file_read", given.clone(), "interactive").await
        }
    }
}

/// The script's writing tools are stand-ins that take `null`. Where the original's own tool
/// of that name refuses it (`second-follow-up.ts`), the port answers as that one does.
fn by_the_originals_own_tool(case: &Case, own: &[Case], mut expected: Value) -> Value {
    let same = case.name.replacen("write ", "call ", 1);
    let refusal = own
        .iter()
        .find(|c| case.op == "write" && c.name == same)
        .and_then(|c| match &c.expect {
            Outcome::Ok(out) => out.get("content"),
            Outcome::Err { .. } => None,
        })
        .filter(|said| {
            said.as_str()
                .is_some_and(|s| s.to_string_lossy().starts_with("Tool execution failed:"))
        });
    if let (Some(said), Value::Object(out)) = (refusal, &mut expected) {
        out.insert("content", said.clone());
        out.insert("isError", Value::from(true));
        out.insert("trace", Value::Array(Vec::new()));
    }
    expected
}

/// `undefined` as a fixture writes it.
fn marked(value: &Value) -> Value {
    match value {
        Value::Undefined => {
            let mut mark = Object::new();
            mark.insert("$js", Value::from("undefined"));
            Value::Object(mark)
        }
        Value::Array(items) => Value::Array(items.iter().map(marked).collect()),
        Value::Object(members) => {
            let mut out = Object::new();
            for (key, member) in members.iter() {
                out.insert(key.clone(), marked(member));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// A tool is given an object here: what the original hands it that is none stays `{}`.
fn as_given_to_a_tool(mut expected: Value) -> Value {
    if let Value::Object(out) = &mut expected
        && let Some(Value::Array(trace)) = out.get_mut("trace")
    {
        for line in trace {
            if let Value::Array(parts) = line
                && parts.first().and_then(Value::as_str) == Some(&JsString::from("ran"))
                && parts[2].as_object().is_none()
            {
                parts[2] = Value::Object(Object::new());
            }
        }
    }
    expected
}

#[test]
fn what_is_no_object_is_judged_mapped_and_counted_as_the_original_does() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AGT3");
    let fixture = fixtures.join("follow-up.json");
    let own = sb_replay::load_here(&fixtures.join("second-follow-up.json")).unwrap();
    let cases: Vec<Case> = sb_replay::load_here(&fixture)
        .unwrap()
        .into_iter()
        .collect();
    assert!(cases.len() > 600, "{}", cases.len());
    run(async move {
        let mut differ = Vec::new();
        for case in &cases {
            if matches!(case.op.as_str(), "plan" | "run") {
                // A step is given an object here as well; none of these hands it anything else.
                let got = chain_itself(case).await;
                let differs = match (&case.expect, &got) {
                    (Outcome::Ok(expected), Outcome::Ok(got)) => {
                        sb_replay::first_difference(expected, &marked(got)).map(|at| at.to_string())
                    }
                    (expected, got) => (expected != got).then(|| format!("{expected:?} / {got:?}")),
                };
                differ.extend(differs.map(|at| format!("{}: {at}", case.name)));
                continue;
            }
            let Outcome::Ok(expected) = &case.expect else {
                panic!("{}: {:?}", case.name, case.expect);
            };
            let expected = as_given_to_a_tool(expected.clone());
            let expected = by_the_originals_own_tool(case, &own, expected);
            let got = replayed(case).await;
            if let Some(at) = sb_replay::first_difference(&expected, &got) {
                differ.push(format!("{}: {at}", case.name));
            }
        }
        assert!(
            differ.is_empty(),
            "{} of {} differ:\n{}",
            differ.len(),
            cases.len(),
            differ.join("\n")
        );
    });
}
