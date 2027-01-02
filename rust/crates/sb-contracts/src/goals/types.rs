//! `goals/types.ts`: goal nodes and trees, the schemas of what the model writes, and the
//! readers of its plans.

use std::collections::HashMap;
use std::sync::LazyLock;

use sb_js::json::{self, Value};
use sb_js::jsre::{self, RegExp};
use sb_js::zod::{self, Schema};
use sb_js::{JsString, number, trim_units};

use crate::goals::goal_validator::{DagNode, FoldableNode, validate_dag};
use crate::str_union::str_union;

/// Goal node identifier.
pub type GoalNodeId = String;

/// `goal_<Date.now()>_<8 hex digits>`.
pub fn generate_goal_node_id() -> Result<GoalNodeId, getrandom::Error> {
    let mut bytes = [0_u8; 4];
    getrandom::fill(&mut bytes)?;
    Ok(format!(
        "goal_{}_{:08x}",
        number::number_to_string(sb_rt::date_now()),
        u32::from_be_bytes(bytes)
    ))
}

str_union!(GoalStatus {
    Pending = "pending",
    Executing = "executing",
    Completed = "completed",
    Failed = "failed",
    Skipped = "skipped",
});

/// The review column of the monitor: display state a person drives.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ReviewStatus {
    None,
    SpecReview,
    QualityReview,
    ReviewPassed,
    ReviewStuck,
    /// A stored text that is none of these: it is handed on and written back as it stands.
    Other(String),
}

impl ReviewStatus {
    pub fn as_str(&self) -> &str {
        match self {
            Self::None => "none",
            Self::SpecReview => "spec_review",
            Self::QualityReview => "quality_review",
            Self::ReviewPassed => "review_passed",
            Self::ReviewStuck => "review_stuck",
            Self::Other(text) => text,
        }
    }

    /// What a row's text says.
    pub fn from_stored(text: &str) -> Self {
        match text {
            "none" => Self::None,
            "spec_review" => Self::SpecReview,
            "quality_review" => Self::QualityReview,
            "review_passed" => Self::ReviewPassed,
            "review_stuck" => Self::ReviewStuck,
            other => Self::Other(other.to_owned()),
        }
    }

    /// One of the five the code itself writes.
    pub fn parse(text: &str) -> Option<Self> {
        Some(Self::from_stored(text)).filter(|status| !matches!(status, Self::Other(_)))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoalNode {
    pub id: GoalNodeId,
    pub parent_id: Option<GoalNodeId>,
    pub task: JsString,
    pub depends_on: Vec<GoalNodeId>,
    pub depth: f64,
    pub status: GoalStatus,
    pub result: Option<JsString>,
    pub error: Option<JsString>,
    pub created_at: f64,
    pub updated_at: f64,
    pub started_at: Option<f64>,
    pub completed_at: Option<f64>,
    pub retry_count: Option<f64>,
    pub redecomposition_count: Option<f64>,
    pub review_status: Option<ReviewStatus>,
    pub review_iterations: Option<f64>,
}

/// `Map<GoalNodeId, GoalNode>`: entries stay in the order their keys were first set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GoalNodes {
    entries: Vec<(GoalNodeId, GoalNode)>,
    index: HashMap<GoalNodeId, usize>,
}

impl GoalNodes {
    pub fn new() -> Self {
        Self::default()
    }

    /// `map.set(id, node)`.
    pub fn set(&mut self, id: GoalNodeId, node: GoalNode) {
        match self.index.get(&id).and_then(|&at| self.entries.get_mut(at)) {
            Some(entry) => entry.1 = node,
            None => {
                self.index.insert(id.clone(), self.entries.len());
                self.entries.push((id, node));
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<&GoalNode> {
        let at = *self.index.get(id)?;
        self.entries.get(at).map(|(_, node)| node)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&GoalNodeId, &GoalNode)> {
        self.entries.iter().map(|(id, node)| (id, node))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl FromIterator<(GoalNodeId, GoalNode)> for GoalNodes {
    fn from_iter<I: IntoIterator<Item = (GoalNodeId, GoalNode)>>(entries: I) -> Self {
        let mut nodes = Self::new();
        for (id, node) in entries {
            nodes.set(id, node);
        }
        nodes
    }
}

/// A goal tree rooted at a single node.
#[derive(Clone, Debug, PartialEq)]
pub struct GoalTree {
    pub root_id: GoalNodeId,
    pub session_id: String,
    pub task_description: JsString,
    pub nodes: GoalNodes,
    pub created_at: f64,
    pub plan_summary: Option<JsString>,
}

/// One node of `LLMDecompositionOutput`.
#[derive(Clone, Debug, PartialEq)]
pub struct LlmDecompositionNode {
    pub id: JsString,
    pub task: JsString,
    pub depends_on: Vec<JsString>,
    pub needs_further_decomposition: Option<bool>,
}

/// What the model returns for sub-goal generation.
#[derive(Clone, Debug, PartialEq)]
pub struct LlmDecompositionOutput {
    pub nodes: Vec<LlmDecompositionNode>,
}

/// A goal node changed status.
#[derive(Clone, Debug, PartialEq)]
pub struct GoalLifecycleEvent {
    pub root_id: GoalNodeId,
    pub node_id: GoalNodeId,
    pub status: GoalStatus,
    pub depth: f64,
    pub timestamp: f64,
}

/// One node of a `GoalBlockOutput`.
#[derive(Clone, Debug, PartialEq)]
pub struct GoalBlockNode {
    pub id: JsString,
    pub task: JsString,
    pub depends_on: Vec<JsString>,
}

/// What the model returns when it takes a request for a goal.
#[derive(Clone, Debug, PartialEq)]
pub struct GoalBlockOutput {
    pub is_goal: bool,
    pub estimated_minutes: f64,
    pub nodes: Vec<GoalBlockNode>,
}

impl DagNode for LlmDecompositionNode {
    fn dag_id(&self) -> &JsString {
        &self.id
    }

    fn depends_on(&self) -> &[JsString] {
        &self.depends_on
    }
}

impl FoldableNode for LlmDecompositionNode {
    fn task(&self) -> &JsString {
        &self.task
    }

    fn rewritten(&self, task: JsString, depends_on: Vec<JsString>) -> Self {
        Self {
            task,
            depends_on,
            ..self.clone()
        }
    }
}

impl DagNode for GoalBlockNode {
    fn dag_id(&self) -> &JsString {
        &self.id
    }

    fn depends_on(&self) -> &[JsString] {
        &self.depends_on
    }
}

fn non_empty() -> Schema {
    zod::string().min(1.0)
}

static LLM_DECOMPOSITION_SCHEMA: LazyLock<Schema> = LazyLock::new(|| {
    let node = zod::object([
        ("id", non_empty()),
        ("task", non_empty()),
        (
            "dependsOn",
            zod::array(zod::string()).default_value(Value::Array(Vec::new())),
        ),
        ("needsFurtherDecomposition", zod::boolean().optional()),
    ]);
    zod::object([("nodes", zod::array(node).min(1.0).max(20.0))])
});

static GOAL_BLOCK_SCHEMA: LazyLock<Schema> = LazyLock::new(|| {
    let node = zod::object([
        ("id", non_empty()),
        ("task", non_empty()),
        (
            "dependsOn",
            zod::array(zod::string().max(64.0))
                .max(20.0)
                .default_value(Value::Array(Vec::new())),
        ),
    ]);
    zod::object([
        ("isGoal", zod::boolean()),
        ("estimatedMinutes", zod::number().positive().max(1440.0)),
        ("nodes", zod::array(node).min(1.0).max(20.0)),
    ])
});

/// `llmDecompositionSchema`.
pub fn llm_decomposition_schema() -> &'static Schema {
    &LLM_DECOMPOSITION_SCHEMA
}

/// `goalBlockSchema`.
pub fn goal_block_schema() -> &'static Schema {
    &GOAL_BLOCK_SCHEMA
}

fn string_of(value: Option<&Value>) -> Option<JsString> {
    match value? {
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

fn strings_of(value: Option<&Value>) -> Option<Vec<JsString>> {
    match value? {
        Value::Array(items) => items.iter().map(|item| string_of(Some(item))).collect(),
        _ => None,
    }
}

fn nodes_of<T>(data: &Value, node: impl Fn(&json::Object) -> Option<T>) -> Option<Vec<T>> {
    match data.as_object()?.get("nodes")? {
        Value::Array(items) => items.iter().map(|item| node(item.as_object()?)).collect(),
        _ => None,
    }
}

/// What a successful parse of `llmDecompositionSchema` holds.
fn decomposition(value: Value) -> Option<LlmDecompositionOutput> {
    let data = llm_decomposition_schema().safe_parse(value).ok()?;
    let nodes = nodes_of(&data, |n| {
        Some(LlmDecompositionNode {
            id: string_of(n.get("id"))?,
            task: string_of(n.get("task"))?,
            depends_on: strings_of(n.get("dependsOn"))?,
            needs_further_decomposition: match n.get("needsFurtherDecomposition") {
                Some(Value::Bool(b)) => Some(*b),
                _ => None,
            },
        })
    })?;
    Some(LlmDecompositionOutput { nodes })
}

/// What a successful parse of `goalBlockSchema` holds.
fn goal_block(value: Value) -> Option<GoalBlockOutput> {
    let data = goal_block_schema().safe_parse(value).ok()?;
    let nodes = nodes_of(&data, |n| {
        Some(GoalBlockNode {
            id: string_of(n.get("id"))?,
            task: string_of(n.get("task"))?,
            depends_on: strings_of(n.get("dependsOn"))?,
        })
    })?;
    let top = data.as_object()?;
    Some(GoalBlockOutput {
        is_goal: matches!(top.get("isGoal"), Some(Value::Bool(true))),
        estimated_minutes: match top.get("estimatedMinutes") {
            Some(Value::Number(n)) => *n,
            _ => return None,
        },
        nodes,
    })
}

/// Builds a tree of depth one under a new root. A dependency on an id the block does not hold
/// is dropped, and a repeated id keeps the last node given to it.
pub fn build_goal_tree_from_block(
    block: &GoalBlockOutput,
    session_id: &str,
    task_description: &JsString,
    plan_summary: Option<&JsString>,
) -> Result<GoalTree, getrandom::Error> {
    let root_id = generate_goal_node_id()?;
    let now = sb_rt::date_now();
    let node = |id: &str, parent_id: Option<&str>, task: &JsString, depends_on, depth| GoalNode {
        id: id.to_owned(),
        parent_id: parent_id.map(str::to_owned),
        task: task.clone(),
        depends_on,
        depth,
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    };
    let mut nodes = GoalNodes::new();
    nodes.set(
        root_id.clone(),
        node(&root_id, None, task_description, Vec::new(), 0.0),
    );
    let mut id_map: HashMap<&JsString, GoalNodeId> = HashMap::new();
    for n in &block.nodes {
        id_map.insert(&n.id, generate_goal_node_id()?);
    }
    for n in &block.nodes {
        let Some(node_id) = id_map.get(&n.id) else {
            continue;
        };
        let depends_on = n
            .depends_on
            .iter()
            .filter_map(|d| id_map.get(d).cloned())
            .collect();
        nodes.set(
            node_id.clone(),
            node(node_id, Some(&root_id), &n.task, depends_on, 1.0),
        );
    }
    Ok(GoalTree {
        root_id,
        session_id: session_id.to_owned(),
        task_description: task_description.clone(),
        plan_summary: plan_summary.map(|s| s.slice(0, Some(4096))),
        nodes,
        created_at: now,
    })
}

/// A constant pattern of the original. `None` only if the engine refused it, which the tests
/// of every pattern rule out.
pub(super) fn pattern(source: &str, flags: &str) -> Option<RegExp> {
    RegExp::from_str(source, flags).ok()
}

/// `text.replace(re, "")`, or `None` when the engine gives up.
fn remove(text: &[u16], source: &str, flags: &str) -> Option<Vec<u16>> {
    jsre::try_replace(text, &mut pattern(source, flags)?, &[]).ok()
}

/// The first group of the first match of a fence pattern.
fn fenced(text: &[u16], source: &str) -> Option<Vec<u16>> {
    let found = pattern(source, "")?.try_exec(text).ok()??;
    found.group(text, 1).map(<[u16]>::to_vec)
}

/// The goal of a ```` ```goal ```` block, or nothing: no block, bad JSON, a shape the schema
/// refuses, or nodes that are no DAG.
pub fn parse_goal_block(text: &JsString) -> Option<GoalBlockOutput> {
    let body = fenced(text.units(), r"```goal\s*\n([\s\S]*?)\n\s*```")?;
    if body.is_empty() {
        return None;
    }
    let cleaned = JsString::from_units(trim_units(&body).to_vec());
    let parsed = json::parse_js(&cleaned).ok()?;
    let block = goal_block(parsed)?;
    if !validate_dag(&block.nodes, None).valid {
        return None;
    }
    Some(block)
}

/// The plan in a model's reply: the last balanced object that fits the schema, else a list.
pub fn parse_llm_output(text: &JsString) -> Option<LlmDecompositionOutput> {
    let cleaned = remove(
        trim_units(text.units()),
        r"<reasoning>[\s\S]*?<\/reasoning>\s*",
        "g",
    )?;
    let mut cleaned = trim_units(&cleaned).to_vec();
    if pattern("^<reasoning>", "i")?.try_test(&cleaned).ok()? {
        cleaned = match cleaned.iter().position(|&u| u == u16::from(b'{')) {
            Some(brace) => cleaned.split_off(brace),
            None => Vec::new(),
        };
    }
    if let Some(body) = fenced(&cleaned, r"```(?:json)?\s*\n([\s\S]*?)\n\s*```")
        && !body.is_empty()
    {
        cleaned = trim_units(&body).to_vec();
    }
    let cleaned = JsString::from_units(cleaned);
    for candidate in balanced_objects(&cleaned).iter().rev() {
        if let Some(plan) = json::parse_js(candidate).ok().and_then(decomposition) {
            return Some(plan);
        }
    }
    parse_plan_list(&cleaned)
}

const PLAN_LINE: &str = r"^\s*(?:[-*•]\s*)?(?:(?:step\s*)?(s\d+|\d+)\s*[.):|\-]\s*)(.+?)\s*$";
const DEPS: &str = r"\(?\s*(?:deps?|depends(?:\s*on)?|after|requires)\s*:?\s*((?:s?\d+\s*(?:,|and|&)?\s*)+)\)?\s*$";

/// `/^s/i.test(x) ? x.toLowerCase() : "s" + x`, for an id of the list: `s` and digits.
fn list_id(id: &[u16]) -> JsString {
    let text = String::from_utf16_lossy(id);
    if text.starts_with(['s', 'S']) {
        JsString::from(sb_js::to_lower_case(&text).as_str())
    } else {
        JsString::from(format!("s{text}").as_str())
    }
}

/// A plan written as a list. A line that names no dependency depends on the line before it.
/// Needs at least two lines.
pub fn parse_plan_list(text: &JsString) -> Option<LlmDecompositionOutput> {
    let line_break = pattern(r"\r?\n", "")?;
    let mut plan_line = pattern(PLAN_LINE, "i")?;
    let mut deps = pattern(DEPS, "i")?;
    let mut separator = pattern(r"\s*(?:,|and|&)\s*", "")?;
    let mut nodes: Vec<Value> = Vec::new();
    let mut previous: Option<JsString> = None;
    for raw in jsre::try_split(text.units(), &line_break, None).ok()? {
        let raw = raw.unwrap_or_default();
        let Some(m) = plan_line.try_exec(&raw).ok()? else {
            continue;
        };
        let (Some(number), Some(rest)) = (m.group(&raw, 1), m.group(&raw, 2)) else {
            continue;
        };
        if number.is_empty() || rest.is_empty() {
            continue;
        }
        let id = list_id(number);
        let mut task = remove(rest, r"\s*\|\s*$", "")?;
        let mut depends_on: Option<Vec<JsString>> = None;
        if let Some(d) = deps.try_exec(&task).ok()?
            && let Some(list) = d.group(&task, 1)
            && !list.is_empty()
        {
            separator.last_index = 0;
            depends_on = Some(
                jsre::try_split(list, &separator, None)
                    .ok()?
                    .into_iter()
                    .filter_map(|x| {
                        let x = x.unwrap_or_default();
                        let x = trim_units(&x);
                        (!x.is_empty()).then(|| list_id(x))
                    })
                    .collect(),
            );
            task.truncate(d.index);
            task = remove(&task, r"[\s|,(]+$", "")?;
        }
        let task = remove(&task, r"^\s*\|\s*", "")?;
        let task = trim_units(&task);
        if task.len() < 4 {
            continue;
        }
        let depends_on = depends_on.unwrap_or_else(|| previous.iter().cloned().collect());
        let mut node = json::Object::new();
        node.insert("id", Value::String(id.clone()));
        node.insert("task", Value::String(JsString::from_units(task.to_vec())));
        node.insert(
            "dependsOn",
            Value::Array(depends_on.into_iter().map(Value::String).collect()),
        );
        nodes.push(Value::Object(node));
        previous = Some(id);
    }
    if nodes.len() < 2 {
        return None;
    }
    let mut plan = json::Object::new();
    plan.insert("nodes", Value::Array(nodes));
    decomposition(Value::Object(plan))
}

/// The top-level `{…}` spans with balanced braces, string-aware, in order of appearance.
pub fn balanced_objects(text: &JsString) -> Vec<JsString> {
    let mut out = Vec::new();
    let mut depth = 0_usize;
    let mut start = None;
    let mut in_string = false;
    let mut escaped = false;
    for (i, &ch) in text.units().iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == u16::from(b'\\') {
                escaped = true;
            } else if ch == u16::from(b'"') {
                in_string = false;
            }
        } else if ch == u16::from(b'"') && depth > 0 {
            in_string = true;
        } else if ch == u16::from(b'{') {
            if depth == 0 {
                start = Some(i);
            }
            depth += 1;
        } else if ch == u16::from(b'}') && depth > 0 {
            depth -= 1;
            if depth == 0
                && let Some(from) = start.take()
                && let Some(span) = text.units().get(from..=i)
            {
                out.push(JsString::from_units(span.to_vec()));
            }
        }
    }
    out
}
