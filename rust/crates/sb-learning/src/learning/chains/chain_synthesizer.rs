//! `learning/chains/chain-synthesizer.ts`: asks a provider for the name, description, mappings
//! and compensations of a candidate chain, stores it as an instinct and registers its tool.

use std::cell::RefCell;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, billed_chat,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::{ChainDetectedEvent, LearningEvent};
use sb_contracts::learning::chains::chain_dag::validate_chain_dag;
use sb_contracts::learning::chains::chain_types::{
    CandidateChain, ChainMetadata, ChainMetadataV2, ChainStepMapping, ChainStepNode,
    ComponentMetadata, LLMChainOutput, LLMChainOutputV2, ToolChainConfig, chain_tool_names,
    compute_composite_metadata, compute_success_rate, llm_chain_output_schema,
    llm_chain_output_v2_schema, parse_llm_json_output, safe_stringify, steps_match_sequence,
};
use sb_contracts::learning::types::{
    CONFIDENCE_THRESHOLDS, Instinct, InstinctStats, InstinctStatus, InstinctType,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_log::secret_patterns::sanitize_secrets;
use sb_rt::{Emit, start};

use super::storage::ChainStorage;
use super::support::{join, js_error, js_max, js_min, logger, meta, text, texts};
use super::tool::{AnyChainMetadata, CompositeTool, CompositeToolMetadata, ToolRegistry};
use crate::host::{date_now, random_uuid};
use crate::learning::storage::learning_storage::InstinctFilter;

const SYNTHESIS_SYSTEM_PROMPT: &str = r#"You are a tool chain synthesizer for an AI development assistant.

Given a recurring sequence of tool calls, generate a composite tool definition:
- name: snake_case, 3-50 chars, starts with lowercase letter (e.g., "read_and_write_file")
- description: human-readable, 10-300 chars
- parameterMappings: describe how data flows between steps
  - Each mapping has: stepIndex (0-based), parameterName, source (userInput/previousOutput/constant), sourceKey (optional), defaultValue (optional)
- inputSchema: JSON schema for the composite tool's input (optional)
- steps: array of step nodes for each tool in the sequence
  - Each step has: stepId ("step_0", "step_1", ...), toolName, dependsOn (array of stepIds this step depends on -- use [] for first step or parallel-capable steps), reversible (boolean), compensatingAction (optional: { toolName: string (must be from available tools list), inputMappings: { paramName: "step_N.fieldName" } })
- isFullyReversible: true only if ALL steps have reversible=true

Available tools for compensation are listed in the user message below.
Tools marked readOnly are always reversible. Tools marked dangerous should be irreversible unless you can identify a specific compensation tool.

Respond ONLY with JSON:
{"name": "...", "description": "...", "parameterMappings": [...], "inputSchema": {...}, "steps": [...], "isFullyReversible": true/false}"#;

/// What `ChainManager` asks of the synthesizer.
pub trait Synthesize {
    fn synthesize(
        &self,
        candidates: Vec<CandidateChain>,
    ) -> LocalFuture<'static, Result<Vec<Rc<dyn ITool>>, AppError>>;
}

struct Inner {
    learning_storage: Rc<dyn ChainStorage>,
    tool_registry: Rc<dyn ToolRegistry>,
    event_bus: Rc<dyn Emit<LearningEvent>>,
    config: ToolChainConfig,
    provider: RefCell<Option<Rc<dyn IAIProvider>>>,
}

#[derive(Clone)]
pub struct ChainSynthesizer(Rc<Inner>);

#[derive(Clone)]
enum LlmOutput {
    V1(LLMChainOutput),
    V2(LLMChainOutputV2),
}

impl LlmOutput {
    fn name(&self) -> &JsString {
        match self {
            Self::V1(o) => &o.name,
            Self::V2(o) => &o.output.name,
        }
    }
}

impl ChainSynthesizer {
    pub fn new(
        learning_storage: Rc<dyn ChainStorage>,
        tool_registry: Rc<dyn ToolRegistry>,
        event_bus: Rc<dyn Emit<LearningEvent>>,
        config: ToolChainConfig,
    ) -> Self {
        Self(Rc::new(Inner {
            learning_storage,
            tool_registry,
            event_bus,
            config,
            provider: RefCell::new(None),
        }))
    }

    pub fn set_provider(&self, provider: Rc<dyn IAIProvider>) {
        *self.0.provider.borrow_mut() = Some(provider);
    }

    /// The provider the boot wired.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn wired_provider(&self) -> Option<Rc<dyn IAIProvider>> {
        self.0.provider.borrow().clone()
    }

    /// Composite tools for the candidates, up to the cycle's budget and the active cap. A
    /// candidate that fails is passed over.
    pub async fn synthesize(
        &self,
        candidates: Vec<CandidateChain>,
    ) -> Result<Vec<CompositeTool>, AppError> {
        if self.0.provider.borrow().is_none() {
            return Ok(Vec::new());
        }

        let active = self
            .0
            .learning_storage
            .get_instincts(&InstinctFilter {
                r#type: Some(InstinctType::ToolChain),
                status: Some(InstinctStatus::Active),
                ..InstinctFilter::default()
            })?
            .len();
        let remaining = js_max(0.0, self.0.config.max_active - active as f64);
        let budget = js_min(
            js_min(self.0.config.llm_budget_per_cycle, remaining),
            candidates.len() as f64,
        );

        let mut created = Vec::new();
        for candidate in &candidates {
            if (created.len() as f64) >= budget || budget.is_nan() {
                break;
            }
            let all_exist = candidate
                .tool_names
                .iter()
                .all(|name| self.0.tool_registry.has(&name.as_str().into()));
            if !all_exist {
                continue;
            }
            // A failure for one candidate does not stop the others.
            if let Ok(Some(tool)) = self.synthesize_one(candidate).await {
                created.push(tool);
            }
        }
        Ok(created)
    }

    /// The body of the loop's `try`.
    async fn synthesize_one(
        &self,
        candidate: &CandidateChain,
    ) -> Result<Option<CompositeTool>, AppError> {
        let this = self.clone();
        let asked = candidate.clone();
        let Some(output) = start(async move { this.call_llm(&asked).await }).await? else {
            return Ok(None);
        };

        // A generated name must not shadow a tool that is no composite.
        let existing = self.0.tool_registry.get_metadata(output.name());
        if existing.is_some_and(|m| m.category.as_str() != "composite") {
            return Ok(None);
        }

        let success_rate = compute_success_rate(candidate.occurrences, candidate.success_count);
        match output {
            LlmOutput::V2(output) => self.build_v2_chain(output, candidate, success_rate),
            LlmOutput::V1(output) => self
                .build_v1_chain(output, candidate, success_rate)
                .map(Some),
        }
    }

    fn build_v2_chain(
        &self,
        llm: LLMChainOutputV2,
        candidate: &CandidateChain,
        success_rate: f64,
    ) -> Result<Option<CompositeTool>, AppError> {
        let sequence = sequence_of(candidate);
        let step_tools: Vec<JsString> = llm.steps.iter().map(|s| s.tool_name.clone()).collect();
        // The steps must run the detected tools and nothing else.
        if !steps_match_sequence(&step_tools, &sequence) {
            logger()?
                .info(
                    "V2 synthesis: rejecting chain whose steps differ from the detected tools",
                    Some(meta([
                        ("chain", text(llm.output.name.clone())),
                        ("detected", texts(&candidate.tool_names)),
                        (
                            "steps",
                            Value::Array(step_tools.into_iter().map(Value::String).collect()),
                        ),
                    ])),
                )
                .map_err(js_error)?;
            return Ok(None);
        }

        let steps = validate_and_fix_dag(llm.steps, &sequence)?;
        let steps = self.validate_compensation_tools(steps)?;
        let is_fully_reversible = steps.iter().all(|s| s.reversible);

        let mut description = llm.output.description.clone();
        if is_fully_reversible {
            description.push_str(" [rollback-capable]");
        }
        let chain = ChainMetadataV2 {
            tool_sequence: sequence,
            steps,
            parameter_mappings: llm.output.parameter_mappings,
            is_fully_reversible,
            success_rate,
            occurrences: candidate.occurrences,
            source_trajectory_ids: None,
            description: Some(llm.output.description),
        };

        self.create_and_register_chain(
            llm.output.name,
            description,
            llm.output.input_schema.unwrap_or_default(),
            AnyChainMetadata::V2(Rc::new(chain)),
            candidate,
            success_rate,
        )
        .map(Some)
    }

    fn build_v1_chain(
        &self,
        llm: LLMChainOutput,
        candidate: &CandidateChain,
        success_rate: f64,
    ) -> Result<CompositeTool, AppError> {
        let chain = ChainMetadata {
            tool_sequence: sequence_of(candidate),
            parameter_mappings: llm.parameter_mappings,
            success_rate,
            occurrences: candidate.occurrences,
            source_trajectory_ids: None,
            description: Some(llm.description.clone()),
        };
        self.create_and_register_chain(
            llm.name,
            llm.description,
            llm.input_schema.unwrap_or_default(),
            AnyChainMetadata::V1(Rc::new(chain)),
            candidate,
            success_rate,
        )
    }

    fn create_and_register_chain(
        &self,
        name: JsString,
        description: JsString,
        input_schema: Object,
        chain: AnyChainMetadata,
        candidate: &CandidateChain,
        success_rate: f64,
    ) -> Result<CompositeTool, AppError> {
        let inner = &self.0;
        let instinct_id = format!("instinct_{}", random_uuid());
        let confidence = js_min(success_rate, CONFIDENCE_THRESHOLDS::MAX_INITIAL);
        let now = date_now();
        let instinct = Instinct {
            id: instinct_id.clone(),
            name: name.clone(),
            r#type: InstinctType::ToolChain,
            status: InstinctStatus::Proposed,
            confidence,
            trigger_pattern: candidate.key.as_str().into(),
            action: stringify(&stored(&chain)).map_err(js_error)?.into(),
            context_conditions: Vec::new(),
            stats: InstinctStats {
                times_suggested: 0.0,
                times_applied: 0.0,
                times_failed: 0.0,
                success_rate: 0.0,
                average_execution_ms: 0.0,
                first_applied_at: None,
                last_applied_at: None,
                read_from: Object::new(),
            },
            created_at: now,
            updated_at: now,
            evolved_to: None,
            source_trajectory_ids: Vec::new(),
            tags: vec!["chain".into(), "composite".into()],
            embedding: None,
            bayesian_alpha: None,
            bayesian_beta: None,
            cooling_started_at: None,
            cooling_failures: None,
            origin_session_id: None,
            origin_boot_count: None,
            cross_session_hit_count: None,
            migrated_at: None,
            factor_recency: None,
            factor_consistency: None,
            factor_scope_breadth: None,
            factor_user_validation: None,
            factor_cross_session: None,
            trust_level: None,
            seed: None,
            scope_type: None,
            user_id: None,
        };
        inner.learning_storage.create_instinct(&instinct)?;

        let tool = CompositeTool::new(
            CompositeToolMetadata {
                name: name.clone(),
                description,
                input_schema,
                chain_metadata: chain.clone(),
                resilience_config: Some(inner.config.resilience.clone()),
            },
            inner.tool_registry.clone(),
            inner.event_bus.clone(),
        );

        let components = component_metadata(inner.tool_registry.as_ref(), &chain);
        inner.tool_registry.register_or_update(
            Rc::new(tool.clone()),
            compute_composite_metadata(&components),
        )?;

        inner
            .event_bus
            .emit(&LearningEvent::ChainDetected(ChainDetectedEvent {
                chain_name: name.to_string_lossy(),
                tool_sequence: candidate.tool_names.clone(),
                occurrences: candidate.occurrences,
                success_rate,
                instinct_id,
                timestamp: now,
            }));
        Ok(tool)
    }

    /// A compensation of a tool that does not exist is dropped with its step's reversibility; a
    /// read-only tool is reversible, and a dangerous one without a compensation is not.
    fn validate_compensation_tools(
        &self,
        steps: Vec<ChainStepNode>,
    ) -> Result<Vec<ChainStepNode>, AppError> {
        let registry = &self.0.tool_registry;
        let mut out = Vec::with_capacity(steps.len());
        for mut step in steps {
            let tool = registry.get_metadata(&step.tool_name);
            if let Some(action) = &step.compensating_action
                && !registry.has(&action.tool_name)
            {
                let mut message =
                    JsString::from("V2 synthesis: stripping invalid compensation for step '");
                message.push(&step.step_id);
                message.push_str("': tool '");
                message.push(&action.tool_name);
                message.push_str("' not found");
                logger()?.info(message, None).map_err(js_error)?;
                step.compensating_action = None;
                step.reversible = false;
            }
            if tool.as_ref().is_some_and(|m| m.read_only) {
                step.reversible = true;
            }
            if tool.is_some_and(|m| m.dangerous) && step.compensating_action.is_none() {
                step.reversible = false;
            }
            out.push(step);
        }
        Ok(out)
    }

    /// The tools a compensation can name, with their `dangerous` and `readOnly` flags.
    fn build_tool_registry_context(&self, tool_names: &[String]) -> JsString {
        let mut lines = vec![
            String::new(),
            "Available tools for compensation:".to_owned(),
        ];
        for name in tool_names {
            let mut flags = Vec::new();
            if let Some(m) = self.0.tool_registry.get_metadata(&name.as_str().into()) {
                if m.dangerous {
                    flags.push("dangerous");
                }
                if m.read_only {
                    flags.push("readOnly");
                }
            }
            let flags = if flags.is_empty() {
                String::new()
            } else {
                format!(" ({})", flags.join(", "))
            };
            lines.push(format!("  - {}{flags}", safe_name(name)));
        }
        lines.join("\n").into()
    }

    async fn call_llm(&self, candidate: &CandidateChain) -> Result<Option<LlmOutput>, AppError> {
        let Some(provider) = self.0.provider.borrow().clone() else {
            return Ok(None);
        };
        let user_message = self.build_user_message(candidate)?;

        let response = billed_chat(
            provider,
            ProviderCallBilling::Ownerless(OwnerlessBilling {
                purpose: "chain-synthesis".to_owned(),
                ownerless: BudgetSource::Daemon,
                campaign_id: None,
                served: None,
            }),
            SYNTHESIS_SYSTEM_PROMPT.into(),
            vec![ConversationMessage::User(UserMessage {
                content: UserContent::Text(user_message),
            })],
            Vec::new(),
            None,
        )
        .await;
        Ok(response.ok().and_then(|r| parse_llm_output(&r.text)))
    }

    fn build_user_message(&self, candidate: &CandidateChain) -> Result<JsString, AppError> {
        let names: Vec<String> = candidate.tool_names.iter().map(|n| safe_name(n)).collect();
        let rate = compute_success_rate(candidate.occurrences, candidate.success_count);
        let mut lines: Vec<JsString> = [
            format!("Tool sequence: {}", names.join(" -> ")),
            format!("Occurrences: {}", number(candidate.occurrences)),
            format!("Success count: {}", number(candidate.success_count)),
            format!(
                "Success rate: {}",
                sb_js::number::to_fixed(rate, 2).map_err(js_error)?
            ),
        ]
        .into_iter()
        .map(JsString::from)
        .collect();

        if !candidate.sample_steps.is_empty() {
            lines.push("".into());
            lines.push("Sample executions:".into());
            for (s, sample) in candidate.sample_steps.iter().enumerate() {
                lines.push(format!("  Sample {}:", s + 1).into());
                for step in sample {
                    let input = safe_stringify(&Value::Object(step.input.clone()), None);
                    let mut line = JsString::from(format!("    {}: input=", step.tool_name));
                    line.push(&sanitize_secrets(input).map_err(js_error)?);
                    lines.push(line);
                }
            }
        }

        lines.push(self.build_tool_registry_context(&candidate.tool_names));
        Ok(join(&lines, "\n"))
    }
}

impl Synthesize for ChainSynthesizer {
    fn synthesize(
        &self,
        candidates: Vec<CandidateChain>,
    ) -> LocalFuture<'static, Result<Vec<Rc<dyn ITool>>, AppError>> {
        let this = self.clone();
        Box::pin(async move {
            let tools = ChainSynthesizer::synthesize(&this, candidates).await?;
            Ok(tools
                .into_iter()
                .map(|t| Rc::new(t) as Rc<dyn ITool>)
                .collect())
        })
    }
}

fn number(n: f64) -> String {
    sb_js::number::number_to_string(n)
}

fn sequence_of(candidate: &CandidateChain) -> Vec<JsString> {
    candidate
        .tool_names
        .iter()
        .map(|n| n.as_str().into())
        .collect()
}

/// `name.replace(/[^\w.-]/g, "_")`, by UTF-16 unit.
fn safe_name(name: &str) -> String {
    name.encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(b) if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-') => char::from(b),
            _ => '_',
        })
        .collect()
}

/// Falls back to a linear chain when the DAG has a cycle or a dangling reference.
fn validate_and_fix_dag(
    steps: Vec<ChainStepNode>,
    tool_names: &[JsString],
) -> Result<Vec<ChainStepNode>, AppError> {
    let dag = validate_chain_dag(&steps);
    if dag.valid {
        return Ok(steps);
    }
    let cycle = dag.cycle_nodes.map(|ids| {
        meta([(
            "cycleNodes",
            Value::Array(ids.into_iter().map(Value::String).collect()),
        )])
    });
    logger()?
        .info(
            "V2 synthesis: cyclic DAG detected, falling back to sequential",
            Some(cycle.unwrap_or_default()),
        )
        .map_err(js_error)?;

    let id = |i: usize| JsString::from(format!("step_{i}"));
    Ok(tool_names
        .iter()
        .enumerate()
        .map(|(i, tool_name)| {
            let original = steps.iter().find(|s| &s.tool_name == tool_name);
            ChainStepNode {
                step_id: id(i),
                tool_name: tool_name.clone(),
                depends_on: i.checked_sub(1).map(id).into_iter().collect(),
                reversible: original.is_some_and(|s| s.reversible),
                compensating_action: original.and_then(|s| s.compensating_action.clone()),
            }
        })
        .collect())
}

fn parse_llm_output(reply: &JsString) -> Option<LlmOutput> {
    if let Some(value) = parse_llm_json_output(reply, &llm_chain_output_v2_schema()) {
        return LLMChainOutputV2::from_parsed(&value).map(LlmOutput::V2);
    }
    let value = parse_llm_json_output(reply, &llm_chain_output_schema())?;
    LLMChainOutput::from_parsed(&value).map(LlmOutput::V1)
}

/// The flags of every tool the chain can run.
pub(super) fn component_metadata(
    registry: &dyn ToolRegistry,
    chain: &AnyChainMetadata,
) -> Vec<Option<ComponentMetadata>> {
    let steps = match chain {
        AnyChainMetadata::V1(_) => None,
        AnyChainMetadata::V2(m) => Some(m.steps.as_slice()),
    };
    chain_tool_names(chain.tool_sequence(), steps)
        .iter()
        .map(|name| {
            registry.get_metadata(name).map(|m| ComponentMetadata {
                dangerous: Some(m.dangerous),
                requires_confirmation: Some(m.requires_confirmation),
                control_plane_only: m.control_plane_only,
                requires_bridge: m.requires_bridge,
            })
        })
        .collect()
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Object {
    fields.into_iter().collect()
}

fn strings(items: &[JsString]) -> Value {
    Value::Array(items.iter().cloned().map(Value::String).collect())
}

fn stored_mapping(m: &ChainStepMapping) -> Value {
    let mut out = object([
        ("stepIndex", Value::Number(m.step_index)),
        ("parameterName", text(m.parameter_name.clone())),
        ("source", text(m.source.as_str())),
    ]);
    if let Some(key) = &m.source_key {
        out.insert("sourceKey", text(key.clone()));
    }
    if let Some(value) = &m.default_value {
        out.insert("defaultValue", value.clone());
    }
    Value::Object(out)
}

fn stored_step(s: &ChainStepNode) -> Value {
    let mut out = object([
        ("stepId", text(s.step_id.clone())),
        ("toolName", text(s.tool_name.clone())),
        ("dependsOn", strings(&s.depends_on)),
        ("reversible", Value::Bool(s.reversible)),
    ]);
    if let Some(action) = &s.compensating_action {
        out.insert(
            "compensatingAction",
            Value::Object(object([
                ("toolName", text(action.tool_name.clone())),
                (
                    "inputMappings",
                    Value::Object(action.input_mappings.clone()),
                ),
            ])),
        );
    }
    Value::Object(out)
}

/// The chain metadata as the instinct's `action` holds it.
fn stored(chain: &AnyChainMetadata) -> Value {
    let mappings = |m: &[ChainStepMapping]| Value::Array(m.iter().map(stored_mapping).collect());
    let mut out = Object::new();
    match chain {
        AnyChainMetadata::V1(m) => {
            out.insert("toolSequence", strings(&m.tool_sequence));
            out.insert("parameterMappings", mappings(&m.parameter_mappings));
            out.insert("successRate", Value::Number(m.success_rate));
            out.insert("occurrences", Value::Number(m.occurrences));
            if let Some(d) = &m.description {
                out.insert("description", text(d.clone()));
            }
        }
        AnyChainMetadata::V2(m) => {
            out.insert("version", Value::Number(2.0));
            out.insert("toolSequence", strings(&m.tool_sequence));
            out.insert(
                "steps",
                Value::Array(m.steps.iter().map(stored_step).collect()),
            );
            out.insert("parameterMappings", mappings(&m.parameter_mappings));
            out.insert("isFullyReversible", Value::Bool(m.is_fully_reversible));
            out.insert("successRate", Value::Number(m.success_rate));
            out.insert("occurrences", Value::Number(m.occurrences));
            if let Some(d) = &m.description {
                out.insert("description", text(d.clone()));
            }
        }
    }
    Value::Object(out)
}
