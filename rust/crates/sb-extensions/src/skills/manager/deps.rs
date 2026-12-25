//! Turns the registry's partition reason into one that names what the required skill is.

use std::collections::{HashMap, HashSet};

use hashlink::LinkedHashMap;
use sb_contracts::skills::types::SkillEntry;
use sb_js::{DepthGuard, JsError};

/// Memoized; a cycle is reported as such before any recursion can loop.
pub struct DependencyFailureExplainer<'a> {
    unresolvable: &'a LinkedHashMap<String, String>,
    graph: &'a LinkedHashMap<String, Vec<String>>,
    entries: &'a LinkedHashMap<String, SkillEntry>,
    memo: HashMap<String, String>,
    visiting: HashSet<String>,
    depth: DepthGuard,
}

impl<'a> DependencyFailureExplainer<'a> {
    pub fn new(
        unresolvable: &'a LinkedHashMap<String, String>,
        graph: &'a LinkedHashMap<String, Vec<String>>,
        entries: &'a LinkedHashMap<String, SkillEntry>,
    ) -> Self {
        DependencyFailureExplainer {
            unresolvable,
            graph,
            entries,
            memo: HashMap::new(),
            visiting: HashSet::new(),
            depth: DepthGuard::new(4000),
        }
    }

    pub fn explain(&mut self, name: &str) -> Result<String, JsError> {
        if let Some(known) = self.memo.get(name) {
            return Ok(known.clone());
        }
        let reason = self
            .unresolvable
            .get(name)
            .cloned()
            .unwrap_or_else(|| "unknown".to_owned());
        let text = if reason.starts_with("circular dependency") || self.visiting.contains(name) {
            format!("Skill dependency cycle: {reason}")
        } else {
            self.visiting.insert(name.to_owned());
            let mut text = format!("Required skill {reason}");
            let graph = self.graph;
            for dep in graph.get(name).into_iter().flatten() {
                if !graph.contains_key(dep) {
                    text = match self.entries.get(dep) {
                        Some(parked) => {
                            let why = parked
                                .gate_reason
                                .as_ref()
                                .filter(|r| !r.is_empty())
                                .map_or_else(String::new, |r| {
                                    format!(" ({})", r.to_string_lossy())
                                });
                            format!("Required skill \"{dep}\" is {}{why}", parked.status)
                        }
                        None => format!("Required skill \"{dep}\" was not discovered"),
                    };
                    break;
                }
                if self.unresolvable.contains_key(dep) {
                    // The guard is taken out for the level it counts.
                    let mut depth = std::mem::replace(&mut self.depth, DepthGuard::new(0));
                    let inner = depth.enter(|inside| {
                        std::mem::swap(&mut self.depth, inside);
                        let inner = self.explain(dep);
                        std::mem::swap(&mut self.depth, inside);
                        inner
                    });
                    self.depth = depth;
                    text = format!("Required skill \"{dep}\" is gated ({})", inner??);
                    break;
                }
            }
            self.visiting.remove(name);
            text
        };
        self.memo.insert(name.to_owned(), text.clone());
        Ok(text)
    }
}
