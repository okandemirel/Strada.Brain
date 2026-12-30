//! The goal tree as the supervisor reads it: the tree the monitor shows, the leaves that are
//! dispatched, and what a rejected node takes with it.

use std::collections::{HashMap, HashSet};

use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_goals::supervisor::supervisor_types::TaggedGoalNode;
use sb_js::{JsString, trim_units};

/// An insertion-ordered set of node ids.
#[derive(Clone, Default)]
pub struct OrderedIds {
    order: Vec<String>,
    seen: HashSet<String>,
}

impl OrderedIds {
    pub fn add(&mut self, id: &str) {
        if self.seen.insert(id.to_string()) {
            self.order.push(id.to_string());
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.seen.contains(id)
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &String> {
        self.order.iter()
    }
}

impl<'a> FromIterator<&'a str> for OrderedIds {
    fn from_iter<I: IntoIterator<Item = &'a str>>(ids: I) -> Self {
        let mut set = Self::default();
        for id in ids {
            set.add(id);
        }
        set
    }
}

fn trimmed(text: &JsString) -> &[u16] {
    trim_units(text.units())
}

/// A display-only copy of the tree: the nodes that carry the planning prompt are relabelled with
/// the visible task. Ids are kept.
pub(crate) fn build_visible_goal_tree(goal_tree: &GoalTree, task: &JsString) -> GoalTree {
    let normalized = trimmed(task);
    let original = trimmed(&goal_tree.task_description);
    if normalized.is_empty() || original == normalized {
        return goal_tree.clone();
    }
    let normalized = JsString::from_units(normalized.to_vec());
    let mut nodes = goal_tree.nodes.clone();
    for (node_id, node) in goal_tree.nodes.iter() {
        if trimmed(&node.task) != original {
            continue;
        }
        let mut relabelled = node.clone();
        relabelled.task = normalized.clone();
        nodes.set(node_id.clone(), relabelled);
    }
    GoalTree {
        task_description: normalized,
        nodes,
        ..goal_tree.clone()
    }
}

/// The tree of the DAG payload: the display tree, or the decomposed one with its labels if the two
/// ever differ in their ids.
pub(crate) fn build_aligned_dag_tree(decomposed: &GoalTree, visible: GoalTree) -> GoalTree {
    let same_root = visible.root_id == decomposed.root_id;
    let same_ids = visible.nodes.len() == decomposed.nodes.len()
        && decomposed
            .nodes
            .iter()
            .all(|(id, _)| visible.nodes.get(id).is_some());
    if same_root && same_ids {
        return visible;
    }
    let mut nodes = decomposed.nodes.clone();
    for (node_id, node) in decomposed.nodes.iter() {
        if let Some(shown) = visible.nodes.get(node_id)
            && shown.task != node.task
        {
            let mut relabelled = node.clone();
            relabelled.task = shown.task.clone();
            nodes.set(node_id.clone(), relabelled);
        }
    }
    GoalTree {
        task_description: visible.task_description,
        nodes,
        ..decomposed.clone()
    }
}

pub(crate) fn build_display_task_labels(
    nodes: &[TaggedGoalNode],
    visible: &GoalTree,
) -> HashMap<String, JsString> {
    nodes
        .iter()
        .filter_map(|node| {
            let shown = visible.nodes.get(&node.id)?;
            Some((node.id.clone(), shown.task.clone()))
        })
        .collect()
}

/// The units of work: nodes that are neither completed, the root nor a parent of other nodes,
/// each with every edge that touched such a parent rewired onto the leaves that replace it.
pub(crate) fn extract_leaf_nodes(tree: &GoalTree) -> Vec<GoalNode> {
    let dependencies: HashMap<String, Vec<String>> =
        effective_leaf_dependencies(tree).into_iter().collect();
    let mut nodes = Vec::new();
    for (id, node) in tree.nodes.iter() {
        if node.status == GoalStatus::Completed {
            continue;
        }
        let Some(rewired) = dependencies.get(id) else {
            continue;
        };
        let mut leaf = node.clone();
        leaf.depends_on = rewired.clone();
        nodes.push(leaf);
    }
    nodes
}

struct Scaffold<'a> {
    tree: &'a GoalTree,
    children: HashMap<&'a str, Vec<&'a str>>,
    /// Leaf descendants of a scaffolding node, memoised.
    leaves: HashMap<String, Vec<String>>,
}

impl<'a> Scaffold<'a> {
    fn is_scaffolding(&self, id: &str) -> bool {
        id != self.tree.root_id && self.children.contains_key(id)
    }

    /// Walks the children with a list of its own: a tree of any depth takes no stack, and
    /// `visiting` stops a malformed parent chain.
    fn collect_leaves(&mut self, id: &str) -> Vec<String> {
        struct Frame {
            id: String,
            next: usize,
            found: Vec<String>,
        }
        if let Some(cached) = self.leaves.get(id) {
            return cached.clone();
        }
        let mut visiting: HashSet<String> = HashSet::from([id.to_string()]);
        let mut stack = vec![Frame {
            id: id.to_string(),
            next: 0,
            found: Vec::new(),
        }];
        loop {
            let Some(frame) = stack.last_mut() else {
                return Vec::new();
            };
            let child = self
                .children
                .get(frame.id.as_str())
                .and_then(|c| c.get(frame.next))
                .copied();
            let Some(child) = child else {
                let Some(done) = stack.pop() else {
                    return Vec::new();
                };
                self.leaves.insert(done.id, done.found.clone());
                match stack.last_mut() {
                    Some(parent) => parent.found.extend(done.found),
                    None => return done.found,
                }
                continue;
            };
            frame.next += 1;
            if !self.is_scaffolding(child) {
                frame.found.push(child.to_string());
            } else if let Some(cached) = self.leaves.get(child) {
                frame.found.extend(cached.iter().cloned());
            } else if visiting.insert(child.to_string()) {
                stack.push(Frame {
                    id: child.to_string(),
                    next: 0,
                    found: Vec::new(),
                });
            }
        }
    }

    fn parent_of(&self, id: &str) -> Option<&'a str> {
        self.tree.nodes.get(id)?.parent_id.as_deref()
    }

    fn is_ancestor_of(&self, candidate: &str, node: &str) -> bool {
        let mut seen = HashSet::new();
        let mut current = self.parent_of(node);
        while let Some(id) = current {
            if !seen.insert(id) {
                break;
            }
            if id == candidate {
                return true;
            }
            current = self.parent_of(id);
        }
        false
    }

    fn rewire(&mut self, node: &str, dependencies: &[String], into: &mut OrderedIds) {
        for dependency in dependencies {
            if !self.is_scaffolding(dependency) {
                if dependency != node {
                    into.add(dependency);
                }
                continue;
            }
            if self.is_ancestor_of(dependency, node) {
                continue;
            }
            for leaf in self.collect_leaves(dependency) {
                if leaf != node {
                    into.add(&leaf);
                }
            }
        }
    }
}

/// Every leaf's dependencies as the executor schedules them: a dependency on scaffolding means its
/// leaves, a leaf inherits its scaffolding ancestors' dependencies, and a dependency on an
/// ancestor of the node is already satisfied. Keyed by leaf id, in the tree's order.
pub fn effective_leaf_dependencies(tree: &GoalTree) -> Vec<(String, Vec<String>)> {
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for (_, node) in tree.nodes.iter() {
        if let Some(parent) = node.parent_id.as_deref() {
            children.entry(parent).or_default().push(&node.id);
        }
    }
    let mut scaffold = Scaffold {
        tree,
        children,
        leaves: HashMap::new(),
    };
    let mut out = Vec::new();
    for (id, node) in tree.nodes.iter() {
        if *id == tree.root_id || scaffold.is_scaffolding(id) {
            continue;
        }
        let mut dependencies = OrderedIds::default();
        scaffold.rewire(id, &node.depends_on, &mut dependencies);
        let mut seen = HashSet::new();
        let mut ancestor_id = node.parent_id.as_deref();
        while let Some(current) = ancestor_id {
            if current == tree.root_id || !seen.insert(current) {
                break;
            }
            let Some(ancestor) = tree.nodes.get(current) else {
                break;
            };
            scaffold.rewire(id, &ancestor.depends_on, &mut dependencies);
            ancestor_id = ancestor.parent_id.as_deref();
        }
        out.push((id.clone(), dependencies.order));
    }
    out
}

/// The rejected nodes and everything that depends on them, transitively.
pub fn dependent_closure(tree: Option<&GoalTree>, rejected: &OrderedIds) -> Vec<String> {
    let mut out = rejected.clone();
    let Some(tree) = tree else {
        return out.order;
    };
    let dependencies = effective_leaf_dependencies(tree);
    let mut grew = true;
    while grew {
        grew = false;
        for (id, node_dependencies) in &dependencies {
            if out.has(id) {
                continue;
            }
            if node_dependencies.iter().any(|d| out.has(d)) {
                out.add(id);
                grew = true;
            }
        }
    }
    out.order
}

/// The rows a rejection rewrites: the rejected nodes and every completed node that depends on them.
pub fn invalidation_targets(tree: Option<&GoalTree>, rejected: &OrderedIds) -> Vec<String> {
    let mut out: Vec<String> = rejected.iter().cloned().collect();
    for id in dependent_closure(tree, rejected) {
        if rejected.has(&id) {
            continue;
        }
        let completed = tree
            .and_then(|t| t.nodes.get(&id))
            .is_some_and(|n| n.status == GoalStatus::Completed);
        if completed {
            out.push(id);
        }
    }
    out
}
