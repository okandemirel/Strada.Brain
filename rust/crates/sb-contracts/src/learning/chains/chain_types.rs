//! `learning/chains/chain-types.ts`: the schemas, types and helpers of tool chain synthesis.
//!
//! A schema gives the parsed value as `zod` does (`Schema::safe_parse`); `from_parsed` reads
//! that value into its type, and gives `None` for a value no parse gives.

use sb_js::JsString;
use sb_js::json::{Object, Value, parse_js, stringify};
use sb_js::jsre::RegExp;
use sb_js::trim_units;
use sb_js::zod::{self, Schema};

pub use crate::config::subsystem_config_types::{ChainResilienceConfig, ToolChainConfig};
use crate::core::tool_registry_types::ToolCategory;
use crate::goals::goal_validator::DagNode;
use crate::learning::types::TrajectoryStep;
use crate::str_union::str_union;

// ── Schemas ────────────────────────────────────────────────────────────────

fn count() -> Schema {
    zod::number().int().min(1.0)
}

fn rate() -> Schema {
    zod::number().min(0.0).max(1.0)
}

fn tool_sequence() -> Schema {
    zod::array(zod::string()).min(2.0).max(10.0)
}

/// `ChainStepMappingSchema`: how data flows from one tool to the next.
pub fn chain_step_mapping_schema() -> Schema {
    zod::object([
        ("stepIndex", zod::number().int().min(0.0)),
        ("parameterName", zod::string()),
        (
            "source",
            zod::enumeration(["userInput", "previousOutput", "constant"]),
        ),
        ("sourceKey", zod::string().optional()),
        ("defaultValue", zod::unknown().optional()),
    ])
}

/// `ChainMetadataSchema`: a tool chain pattern, stored as an instinct's action.
pub fn chain_metadata_schema() -> Schema {
    zod::object([
        ("toolSequence", tool_sequence()),
        ("parameterMappings", zod::array(chain_step_mapping_schema())),
        ("successRate", rate()),
        ("occurrences", count()),
        ("sourceTrajectoryIds", zod::array(zod::string()).optional()),
        ("description", zod::string().optional()),
    ])
}

/// `LLMChainOutputSchema`.
pub fn llm_chain_output_schema() -> Schema {
    zod::object([
        (
            "name",
            zod::string()
                .min(3.0)
                .max(50.0)
                .regex(r"^[a-z][a-z0-9_]*$", ""),
        ),
        ("description", zod::string().min(10.0).max(300.0)),
        ("parameterMappings", zod::array(chain_step_mapping_schema())),
        (
            "inputSchema",
            zod::record(zod::string(), zod::unknown()).optional(),
        ),
    ])
}

/// `CompensatingActionSchema`.
pub fn compensating_action_schema() -> Schema {
    zod::object([
        ("toolName", zod::string()),
        ("inputMappings", zod::record(zod::string(), zod::string())),
    ])
}

/// `ChainStepNodeSchema`.
pub fn chain_step_node_schema() -> Schema {
    zod::object([
        ("stepId", zod::string()),
        ("toolName", zod::string()),
        (
            "dependsOn",
            zod::array(zod::string()).default_value(Value::Array(Vec::new())),
        ),
        (
            "reversible",
            zod::boolean().default_value(Value::Bool(false)),
        ),
        (
            "compensatingAction",
            compensating_action_schema().optional(),
        ),
    ])
}

/// `ChainMetadataV2Schema`: with DAG structure and reversibility.
pub fn chain_metadata_v2_schema() -> Schema {
    zod::object([
        ("version", zod::literal(Value::Number(2.0))),
        ("toolSequence", tool_sequence()),
        (
            "steps",
            zod::array(chain_step_node_schema()).min(2.0).max(10.0),
        ),
        ("parameterMappings", zod::array(chain_step_mapping_schema())),
        ("isFullyReversible", zod::boolean()),
        ("successRate", rate()),
        ("occurrences", count()),
        ("sourceTrajectoryIds", zod::array(zod::string()).optional()),
        ("description", zod::string().optional()),
    ])
}

/// `LLMChainOutputV2Schema`.
pub fn llm_chain_output_v2_schema() -> Schema {
    llm_chain_output_schema().extend([
        ("steps", zod::array(chain_step_node_schema())),
        ("isFullyReversible", zod::boolean()),
    ])
}

// ── Types ──────────────────────────────────────────────────────────────────

fn text(o: &Object, name: &str) -> Option<JsString> {
    o.get(name)?.as_str().cloned()
}

fn texts(value: &Value) -> Option<Vec<JsString>> {
    value
        .as_array()?
        .iter()
        .map(|v| v.as_str().cloned())
        .collect()
}

fn list<T>(o: &Object, name: &str, each: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    o.get(name)?.as_array()?.iter().map(each).collect()
}

fn number(o: &Object, name: &str) -> Option<f64> {
    o.get(name)?.as_number()
}

str_union!(ParameterSource {
    UserInput = "userInput",
    PreviousOutput = "previousOutput",
    Constant = "constant",
});

/// One parameter mapping between chain steps.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainStepMapping {
    pub step_index: f64,
    pub parameter_name: JsString,
    pub source: ParameterSource,
    pub source_key: Option<JsString>,
    pub default_value: Option<Value>,
}

impl ChainStepMapping {
    pub fn from_parsed(value: &Value) -> Option<Self> {
        let o = value.as_object()?;
        Some(Self {
            step_index: number(o, "stepIndex")?,
            parameter_name: text(o, "parameterName")?,
            source: ParameterSource::parse(&o.get("source")?.as_str()?.to_utf8()?)?,
            source_key: text(o, "sourceKey"),
            default_value: o.get("defaultValue").cloned(),
        })
    }
}

/// A tool chain pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainMetadata {
    pub tool_sequence: Vec<JsString>,
    pub parameter_mappings: Vec<ChainStepMapping>,
    pub success_rate: f64,
    pub occurrences: f64,
    pub source_trajectory_ids: Option<Vec<JsString>>,
    /// The synthesized tool description.
    pub description: Option<JsString>,
}

impl ChainMetadata {
    pub fn from_parsed(value: &Value) -> Option<Self> {
        let o = value.as_object()?;
        Some(Self {
            tool_sequence: texts(o.get("toolSequence")?)?,
            parameter_mappings: list(o, "parameterMappings", ChainStepMapping::from_parsed)?,
            success_rate: number(o, "successRate")?,
            occurrences: number(o, "occurrences")?,
            source_trajectory_ids: o.get("sourceTrajectoryIds").and_then(texts),
            description: text(o, "description"),
        })
    }
}

/// What the LLM gives for a new composite tool.
#[derive(Clone, Debug, PartialEq)]
pub struct LLMChainOutput {
    pub name: JsString,
    pub description: JsString,
    pub parameter_mappings: Vec<ChainStepMapping>,
    pub input_schema: Option<Object>,
}

impl LLMChainOutput {
    pub fn from_parsed(value: &Value) -> Option<Self> {
        let o = value.as_object()?;
        Some(Self {
            name: text(o, "name")?,
            description: text(o, "description")?,
            parameter_mappings: list(o, "parameterMappings", ChainStepMapping::from_parsed)?,
            input_schema: o.get("inputSchema").and_then(Value::as_object).cloned(),
        })
    }
}

/// What undoes a step.
#[derive(Clone, Debug, PartialEq)]
pub struct CompensatingAction {
    pub tool_name: JsString,
    /// Compensation parameter to source output key; every value is a string.
    pub input_mappings: Object,
}

impl CompensatingAction {
    pub fn from_parsed(value: &Value) -> Option<Self> {
        let o = value.as_object()?;
        Some(Self {
            tool_name: text(o, "toolName")?,
            input_mappings: o.get("inputMappings")?.as_object()?.clone(),
        })
    }
}

/// A single step of the chain DAG.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainStepNode {
    pub step_id: JsString,
    pub tool_name: JsString,
    pub depends_on: Vec<JsString>,
    pub reversible: bool,
    pub compensating_action: Option<CompensatingAction>,
}

impl ChainStepNode {
    pub fn from_parsed(value: &Value) -> Option<Self> {
        let o = value.as_object()?;
        Some(Self {
            step_id: text(o, "stepId")?,
            tool_name: text(o, "toolName")?,
            depends_on: texts(o.get("dependsOn")?)?,
            reversible: o.get("reversible")?.as_bool()?,
            compensating_action: match o.get("compensatingAction") {
                None | Some(Value::Undefined) => None,
                Some(v) => Some(CompensatingAction::from_parsed(v)?),
            },
        })
    }
}

impl DagNode for ChainStepNode {
    fn dag_id(&self) -> &JsString {
        &self.step_id
    }

    fn depends_on(&self) -> &[JsString] {
        &self.depends_on
    }
}

/// Chain metadata with a DAG. `version` is always 2 and has no field.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainMetadataV2 {
    pub tool_sequence: Vec<JsString>,
    pub steps: Vec<ChainStepNode>,
    pub parameter_mappings: Vec<ChainStepMapping>,
    pub is_fully_reversible: bool,
    pub success_rate: f64,
    pub occurrences: f64,
    pub source_trajectory_ids: Option<Vec<JsString>>,
    pub description: Option<JsString>,
}

impl ChainMetadataV2 {
    pub fn from_parsed(value: &Value) -> Option<Self> {
        let o = value.as_object()?;
        Some(Self {
            tool_sequence: texts(o.get("toolSequence")?)?,
            steps: list(o, "steps", ChainStepNode::from_parsed)?,
            parameter_mappings: list(o, "parameterMappings", ChainStepMapping::from_parsed)?,
            is_fully_reversible: o.get("isFullyReversible")?.as_bool()?,
            success_rate: number(o, "successRate")?,
            occurrences: number(o, "occurrences")?,
            source_trajectory_ids: o.get("sourceTrajectoryIds").and_then(texts),
            description: text(o, "description"),
        })
    }
}

/// The LLM's output with steps and reversibility.
#[derive(Clone, Debug, PartialEq)]
pub struct LLMChainOutputV2 {
    pub output: LLMChainOutput,
    pub steps: Vec<ChainStepNode>,
    pub is_fully_reversible: bool,
}

impl LLMChainOutputV2 {
    pub fn from_parsed(value: &Value) -> Option<Self> {
        let o = value.as_object()?;
        Some(Self {
            output: LLMChainOutput::from_parsed(value)?,
            steps: list(o, "steps", ChainStepNode::from_parsed)?,
            is_fully_reversible: o.get("isFullyReversible")?.as_bool()?,
        })
    }
}

str_union!(RollbackStepState {
    RolledBack = "rolledBack",
    RollbackFailed = "rollbackFailed",
});

/// How one step's rollback went.
#[derive(Clone, Debug, PartialEq)]
pub struct RollbackStepResult {
    pub step_id: JsString,
    pub tool: JsString,
    pub success: bool,
    pub duration_ms: f64,
    pub state: RollbackStepState,
}

str_union!(RollbackFinalState {
    FullyRolledBack = "fully_rolled_back",
    PartiallyRolledBack = "partially_rolled_back",
    RollbackFailed = "rollback_failed",
});

#[derive(Clone, Debug, PartialEq)]
pub struct RollbackReport {
    pub steps_completed: Vec<JsString>,
    pub steps_rolled_back: Vec<RollbackStepResult>,
    pub rollback_failures: Vec<JsString>,
    pub final_state: RollbackFinalState,
}

/// The config used when none is provided.
pub const DEFAULT_RESILIENCE_CONFIG: ChainResilienceConfig = ChainResilienceConfig {
    rollback_enabled: false,
    parallel_enabled: false,
    max_parallel_branches: 4.0,
    compensation_timeout_ms: 5000.0,
};

/// A recurring tool sequence that may be worth synthesizing.
#[derive(Clone, Debug, PartialEq)]
pub struct CandidateChain {
    pub tool_names: Vec<String>,
    pub occurrences: f64,
    pub success_count: f64,
    pub sample_steps: Vec<Vec<TrajectoryStep>>,
    /// For deduplication, such as "file_read->file_write".
    pub key: String,
}

// ── Helpers ────────────────────────────────────────────────────────────────

pub fn compute_success_rate(occurrences: f64, success_count: f64) -> f64 {
    if occurrences > 0.0 {
        success_count / occurrences
    } else {
        0.0
    }
}

/// Whether a chain's steps run exactly the tools of its detected sequence: the same tools, each
/// as many times, and at least two.
pub fn steps_match_sequence(step_tools: &[JsString], tool_sequence: &[JsString]) -> bool {
    if step_tools.len() < 2 || step_tools.len() != tool_sequence.len() {
        return false;
    }
    let mut steps: Vec<&JsString> = step_tools.iter().collect();
    let mut sequence: Vec<&JsString> = tool_sequence.iter().collect();
    steps.sort_by(|a, b| a.units().cmp(b.units()));
    sequence.sort_by(|a, b| a.units().cmp(b.units()));
    steps == sequence
}

/// Every tool a chain can run: its sequence and, for a V2 chain (`steps` is `Some`), each
/// step's tool and compensating action.
pub fn chain_tool_names(
    tool_sequence: &[JsString],
    steps: Option<&[ChainStepNode]>,
) -> Vec<JsString> {
    let mut names: Vec<JsString> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let step_names = steps.unwrap_or_default().iter().flat_map(|step| {
        std::iter::once(&step.tool_name)
            .chain(step.compensating_action.as_ref().map(|c| &c.tool_name))
    });
    for name in tool_sequence.iter().chain(step_names) {
        if seen.insert(name) {
            names.push(name.clone());
        }
    }
    names
}

/// The flags of a component tool that a composite inherits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ComponentMetadata {
    pub dangerous: Option<bool>,
    pub requires_confirmation: Option<bool>,
    pub control_plane_only: Option<bool>,
    pub requires_bridge: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompositeMetadata {
    pub category: ToolCategory,
    pub dangerous: bool,
    pub requires_confirmation: bool,
    pub read_only: bool,
    pub control_plane_only: bool,
    pub requires_bridge: bool,
}

/// The most restrictive flags of the component tools; `None` is a tool without metadata.
pub fn compute_composite_metadata(
    component_meta: &[Option<ComponentMetadata>],
) -> CompositeMetadata {
    let any = |flag: fn(&ComponentMetadata) -> Option<bool>| {
        component_meta
            .iter()
            .flatten()
            .any(|m| flag(m) == Some(true))
    };
    CompositeMetadata {
        category: ToolCategory::Composite,
        dangerous: any(|m| m.dangerous),
        requires_confirmation: any(|m| m.requires_confirmation),
        read_only: false,
        control_plane_only: any(|m| m.control_plane_only),
        requires_bridge: any(|m| m.requires_bridge),
    }
}

/// The JSON of an LLM's reply that fits `schema`, as parsed; code fences are stripped. `None`
/// for anything else.
pub fn parse_llm_json_output(text: &JsString, schema: &Schema) -> Option<Value> {
    let mut cleaned = trim_units(text.units()).to_vec();
    let fence = RegExp::from_str(r"^```(?:json)?\s*\n?([\s\S]*?)\n?\s*```$", "")
        .ok()?
        .try_exec(&cleaned)
        .ok()?;
    if let Some(body) = fence.as_ref().and_then(|found| found.group(&cleaned, 1))
        && !body.is_empty()
    {
        cleaned = trim_units(body).to_vec();
    }
    let parsed = parse_js(&JsString::from_units(cleaned)).ok()?;
    schema.safe_parse(parsed).ok()
}

/// `JSON.stringify(value)` cut to `max_len` units with "..." after it. A `Value` cannot make
/// `JSON.stringify` throw, so the original's `String(value)` path has no input here.
pub fn safe_stringify(value: &Value, max_len: Option<i64>) -> JsString {
    let max_len = max_len.unwrap_or(500);
    // `undefined` gives no string there, and `String(undefined)` is the same word.
    let json = stringify(value).unwrap_or_default();
    let mut units: Vec<u16> = json.encode_utf16().collect();
    let len = i64::try_from(units.len()).unwrap_or(i64::MAX);
    if len > max_len {
        // `slice(0, n)`: a negative end counts from the back.
        let end = if max_len < 0 {
            len.saturating_add(max_len).max(0)
        } else {
            max_len
        };
        units.truncate(usize::try_from(end).unwrap_or(0));
        units.extend("...".encode_utf16());
    }
    JsString::from_units(units)
}

/// Whether `shorter` appears as a contiguous run within `longer`.
pub fn is_contiguous_subsequence(shorter: &[JsString], longer: &[JsString]) -> bool {
    if shorter.len() > longer.len() {
        return false;
    }
    (0..=longer.len() - shorter.len()).any(|i| longer[i..].starts_with(shorter))
}

/// Sequential, non-reversible steps from a V1 chain.
pub fn migrate_v1_to_v2(v1: &ChainMetadata) -> ChainMetadataV2 {
    let step = |i: usize| JsString::from(format!("step_{i}"));
    ChainMetadataV2 {
        tool_sequence: v1.tool_sequence.clone(),
        steps: v1
            .tool_sequence
            .iter()
            .enumerate()
            .map(|(i, tool_name)| ChainStepNode {
                step_id: step(i),
                tool_name: tool_name.clone(),
                depends_on: i.checked_sub(1).map(step).into_iter().collect(),
                reversible: false,
                compensating_action: None,
            })
            .collect(),
        parameter_mappings: v1.parameter_mappings.clone(),
        is_fully_reversible: false,
        success_rate: v1.success_rate,
        occurrences: v1.occurrences,
        source_trajectory_ids: v1.source_trajectory_ids.clone(),
        description: v1.description.clone(),
    }
}
