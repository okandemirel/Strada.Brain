//! `goals/goal-validator.ts`: the DAG check, the judgement of a plan's shape, and the folding
//! of measurement-only nodes into the work that uses them.

use std::collections::{HashMap, HashSet, VecDeque};

use sb_js::jsre;
use sb_js::{JsString, sort_by, trim_units};

use crate::goals::types::pattern;

/// A node of a graph given as `(id, dependsOn)`.
pub trait DagNode {
    fn dag_id(&self) -> &JsString;
    fn depends_on(&self) -> &[JsString];
}

/// `FoldableNode`. [`FoldableNode::rewritten`] is `{ ...node, task, dependsOn }`.
pub trait FoldableNode: DagNode + Clone {
    fn task(&self) -> &JsString;
    fn rewritten(&self, task: JsString, depends_on: Vec<JsString>) -> Self;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DagValidationResult {
    pub valid: bool,
    pub topological_order: Option<Vec<JsString>>,
    pub cycle_nodes: Option<Vec<JsString>>,
    pub dangling_refs: Option<Vec<JsString>>,
}

/// Dangling references first, then Kahn's algorithm. Nodes that share an id count as cycle
/// trouble: the sort gives one place to the id and there are more nodes than places.
pub fn validate_dag<N: DagNode>(nodes: &[N], _max_depth: Option<f64>) -> DagValidationResult {
    let invalid = |cycle_nodes, dangling_refs| DagValidationResult {
        valid: false,
        topological_order: None,
        cycle_nodes,
        dangling_refs,
    };
    let node_ids: HashSet<&JsString> = nodes.iter().map(DagNode::dag_id).collect();

    let dangling: Vec<JsString> = nodes
        .iter()
        .flat_map(DagNode::depends_on)
        .filter(|dep| !node_ids.contains(dep))
        .cloned()
        .collect();
    if !dangling.is_empty() {
        return invalid(None, Some(dangling));
    }

    let mut adjacency: HashMap<&JsString, Vec<&JsString>> = HashMap::new();
    // `inDegree`, with the order its keys were first set in.
    let mut in_degree: HashMap<&JsString, usize> = HashMap::new();
    let mut keys: Vec<&JsString> = Vec::new();
    for node in nodes {
        adjacency.insert(node.dag_id(), Vec::new());
        if in_degree.insert(node.dag_id(), 0).is_none() {
            keys.push(node.dag_id());
        }
    }
    for node in nodes {
        for dep in node.depends_on() {
            adjacency.entry(dep).or_default().push(node.dag_id());
            *in_degree.entry(node.dag_id()).or_default() += 1;
        }
    }

    let mut queue: VecDeque<&JsString> = keys
        .into_iter()
        .filter(|id| in_degree.get(id) == Some(&0))
        .collect();
    let mut order: Vec<&JsString> = Vec::new();
    while let Some(current) = queue.pop_front() {
        order.push(current);
        for &neighbor in adjacency.get(current).map_or(&[][..], Vec::as_slice) {
            let degree = in_degree.entry(neighbor).or_insert(1);
            // Every edge into a node is taken once, so this does not go below zero.
            *degree = degree.saturating_sub(1);
            if *degree == 0 {
                queue.push_back(neighbor);
            }
        }
    }

    if order.len() != nodes.len() {
        let visited: HashSet<&JsString> = order.into_iter().collect();
        let cycle = nodes
            .iter()
            .map(DagNode::dag_id)
            .filter(|id| !visited.contains(id))
            .cloned()
            .collect();
        return invalid(Some(cycle), None);
    }

    DagValidationResult {
        valid: true,
        topological_order: Some(order.into_iter().cloned().collect()),
        cycle_nodes: None,
        dangling_refs: None,
    }
}

/// Verbs that change the project or produce an artifact, anywhere in the task text.
const WORK: &str = r"\b(?:re-?)?(create|generate|draw|paint|write|bind|place|instantiate|implement|add|replace|fix|build|import|compose|record|configure|wire|assemble|edit|update|refactor|remove|delete|rename|migrate|convert|apply|set up|setup|install|execute|verify|capture|deliver|produce|ship|author|animate|script|attach|spawn|hook up|populate|tune|polish|export|commit|register|integrate|document)\b";
/// Verbs that only look, judged on the task's leading verb.
const EXPLORATION_LEAD: &str = r"^\W*(?:\d+[.)]\s*)?(explore|vault_search|search|read|analy[sz]e|inventory|list|review|understand|survey|audit|examine|scan|grep|look|gather|collect|catalog)\b";
const READ_ONLY_REQUEST: &str = r"^\W*(?:please\s+)?(review|audit|analy[sz]e|assess|evaluate|summari[sz]e|report on|report|explain|investigate|diagnose|measure|compare|inventory|describe|inspect)\b";
const TOOL_CALL_LEAD: &str =
    r"^\W*(?:\d+[.)]\s*)?(?:call|run|invoke|execute|use)\s+(?:the\s+)?`?([a-z][a-z0-9_]*)`?";
const MEASUREMENT_TOOL: &str =
    r"(measure|verify|check|count|inventory|status|analy[sz]e|list|inspect|diagnos|audit)";
/// Verbs that only report what a measurement said.
const REPORTING: &str = r"\b(record|report|output|note|list|verify|measure|capture|document|save|store|print|return|write down|summari[sz]e)\b";
/// A node whose whole job is reporting.
const REPORT_LEAD: &str =
    r"^\W*(?:\d+[.)]\s*)?(?:output|report|record|summari[sz]e|document|note|state|print)\b";

/// `/source/i.test(text)`.
fn matches(source: &str, text: &[u16]) -> bool {
    pattern(source, "i").is_some_and(|mut re| re.test(text))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanShapeVerdict {
    /// Two or more nodes, every one of them only looking.
    pub exploration_only: bool,
    pub work_nodes: usize,
    pub exploration_nodes: usize,
}

/// Whether a plan, given as the tasks of its nodes, is all looking and no doing.
pub fn judge_plan_shape<'a>(tasks: impl IntoIterator<Item = &'a JsString>) -> PlanShapeVerdict {
    let mut nodes = 0;
    let mut work_nodes = 0;
    let mut exploration_nodes = 0;
    for task in tasks {
        nodes += 1;
        if matches(WORK, task.units()) {
            work_nodes += 1;
        } else if matches(EXPLORATION_LEAD, task.units()) {
            exploration_nodes += 1;
        }
    }
    PlanShapeVerdict {
        exploration_only: nodes >= 2 && work_nodes == 0 && exploration_nodes == nodes,
        work_nodes,
        exploration_nodes,
    }
}

/// A request that asks for reading, not for change.
pub fn is_read_only_request(task: &JsString) -> bool {
    matches(READ_ONLY_REQUEST, task.units())
}

/// `!WORK_RE.test(text.replace(REPORTING_RE, ""))`.
fn only_reports(text: &[u16]) -> bool {
    pattern(REPORTING, "gi")
        .is_some_and(|mut re| !matches(WORK, &jsre::replace(text, &mut re, &[])))
}

pub fn is_measurement_only_node(task: &JsString) -> bool {
    let text = task.units();
    if let Some(lead) = pattern(TOOL_CALL_LEAD, "i").and_then(|mut re| re.exec(text))
        && let Some(tool) = lead.group(text, 1)
        && matches(MEASUREMENT_TOOL, tool)
    {
        return only_reports(text.get(lead.end..).unwrap_or_default());
    }
    matches(REPORT_LEAD, text) && only_reports(text)
}

#[derive(Clone, Debug, PartialEq)]
pub struct FoldResult<T> {
    pub nodes: Vec<T>,
    /// Ids of the measurement nodes that were folded away.
    pub folded: Vec<JsString>,
}

/// Does `from` depend on `to`, directly or through other nodes?
fn depends_transitively<T: DagNode>(nodes: &[T], from: &JsString, to: &JsString) -> bool {
    let by_id: HashMap<&JsString, &T> = nodes.iter().map(|n| (n.dag_id(), n)).collect();
    let mut seen: HashSet<&JsString> = HashSet::new();
    let mut stack: Vec<&JsString> = by_id
        .get(from)
        .map_or(&[][..], |n| n.depends_on())
        .iter()
        .collect();
    while let Some(id) = stack.pop() {
        if id == to {
            return true;
        }
        if seen.insert(id) {
            stack.extend(by_id.get(id).map_or(&[][..], |n| n.depends_on()));
        }
    }
    false
}

/// `` `${first.trim().replace(/[.\s]+$/, "")}. <joint>: ${second.trim()}` ``.
fn joined(first: &JsString, joint: &str, second: &JsString) -> JsString {
    let mut head = trim_units(first.units()).to_vec();
    if let Some(mut re) = pattern(r"[.\s]+$", "") {
        head = jsre::replace(&head, &mut re, &[]);
    }
    head.extend(joint.encode_utf16());
    head.extend_from_slice(trim_units(second.units()));
    JsString::from_units(head)
}

/// `[...new Set(ids)]`.
fn distinct<'a>(ids: impl Iterator<Item = &'a JsString>) -> Vec<JsString> {
    let mut seen = HashSet::new();
    ids.filter(|id| seen.insert(*id)).cloned().collect()
}

pub fn fold_measurement_nodes<T: FoldableNode>(nodes: &[T]) -> FoldResult<T> {
    let mut working: Vec<T> = nodes.to_vec();
    let mut folded = Vec::new();
    for original in nodes {
        // The node as earlier folds left it, not the one the caller passed in.
        let Some(node) = working
            .iter()
            .find(|n| n.dag_id() == original.dag_id())
            .filter(|n| is_measurement_only_node(n.task()))
            .cloned()
        else {
            continue;
        };
        let id = node.dag_id();
        let prerequisites = node.depends_on();
        if working.iter().any(|n| n.depends_on().contains(id)) {
            working = working
                .into_iter()
                .filter(|n| n.dag_id() != id)
                .map(|n| {
                    if !n.depends_on().contains(id) {
                        return n;
                    }
                    let task = joined(node.task(), ". Then, in this same step: ", n.task());
                    let kept = n.depends_on().iter().filter(|d| *d != id);
                    let depends_on = distinct(kept.chain(prerequisites));
                    n.rewritten(task, depends_on)
                })
                .collect();
            folded.push(id.clone());
        } else if !prerequisites.is_empty() {
            // A trailing measurement ends the last step it followed, last in dependency order
            // and still present.
            let present: Vec<&JsString> = prerequisites
                .iter()
                .filter(|p| working.iter().any(|n| n.dag_id() == *p))
                .collect();
            let downstream_count = |of: &JsString| {
                present
                    .iter()
                    .filter(|other| **other != of && depends_transitively(&working, of, other))
                    .count()
            };
            let mut ranked = present.clone();
            sort_by(&mut ranked, |a, b| {
                downstream_count(b) as f64 - downstream_count(a) as f64
            });
            let Some(&last) = ranked.first() else {
                continue;
            };
            // A host that a carried prerequisite depends on would close a loop.
            if present
                .iter()
                .any(|d| *d != last && depends_transitively(&working, d, last))
            {
                continue;
            }
            let carried: Vec<&JsString> = prerequisites.iter().filter(|d| *d != last).collect();
            working = working
                .into_iter()
                .filter(|n| n.dag_id() != id)
                .map(|n| {
                    if n.dag_id() != last {
                        return n;
                    }
                    let task = joined(n.task(), ". Finally, in this same step: ", node.task());
                    let added = carried.iter().copied().filter(|d| *d != n.dag_id());
                    let depends_on = distinct(n.depends_on().iter().chain(added));
                    n.rewritten(task, depends_on)
                })
                .collect();
            folded.push(id.clone());
        }
    }
    FoldResult {
        nodes: working,
        folded,
    }
}
