//! The event calls found in the text of a file, and the edges between types.

use std::collections::HashSet;

use sb_contracts::intelligence::strada_analyzer::{
    DependencyEdge, DependencyKind, EventAction, EventUsage,
};
use sb_js::{JsError, JsString, Regex};

use super::classifiers::is_interface_name;
use super::source_index::ParsedFile;
use crate::intelligence::csharp_deep_parser::{
    get_classes, get_dependencies, get_injected_dependencies, get_structs, strip_generic_args,
};

/// The `.Publish<T>`, `.Subscribe<T>` and `.Send<T>` of each line.
pub(super) fn scan_event_usage(
    content: &str,
    file_path: &str,
    class_name: &str,
    events: &mut Vec<EventUsage>,
) -> Result<(), JsError> {
    let pattern = Regex::new(r"\.(Publish|Subscribe|Send)<(\w+)>", "g")?;
    for (i, line) in content.split('\n').enumerate() {
        for found in pattern.match_all(line)? {
            let group = |i: usize| found.groups.get(i).cloned().flatten().unwrap_or_default();
            events.push(EventUsage {
                event_type: group(2),
                action: if group(1) == "Subscribe" {
                    EventAction::Subscribe
                } else {
                    EventAction::Publish
                },
                file_path: file_path.to_owned(),
                line_number: (i + 1) as f64,
                class_name: class_name.to_owned(),
            });
        }
    }
    Ok(())
}

/// The edges, each once, in the order they were first seen.
#[derive(Default)]
struct Edges {
    seen: HashSet<String>,
    list: Vec<DependencyEdge>,
}

impl Edges {
    fn add(&mut self, from: &str, to: &str, kind: DependencyKind) {
        if self
            .seen
            .insert(format!("{from}\u{2192}{to}:{}", kind.as_str()))
        {
            self.list.push(DependencyEdge {
                from: from.to_owned(),
                to: to.to_owned(),
                r#type: kind,
            });
        }
    }
}

/// The classes that use each event, in the order the events were first seen.
fn by_event(events: &[EventUsage], action: EventAction) -> Vec<(&str, Vec<&str>)> {
    let mut map: Vec<(&str, Vec<&str>)> = Vec::new();
    for event in events.iter().filter(|e| e.action == action) {
        match map.iter_mut().find(|(name, _)| *name == event.event_type) {
            Some((_, classes)) => classes.push(&event.class_name),
            None => map.push((&event.event_type, vec![&event.class_name])),
        }
    }
    map
}

pub(super) fn build_dependency_graph(
    cached: &[ParsedFile],
    events: &[EventUsage],
) -> Vec<DependencyEdge> {
    let mut edges = Edges::default();
    let text = |s: &JsString| s.to_string_lossy();
    for file in cached {
        for class in get_classes(&file.ast) {
            let name = text(&class.name);
            for base in &class.base_types {
                let clean = strip_generic_args(base);
                let kind = if is_interface_name(&clean) {
                    DependencyKind::Implements
                } else {
                    DependencyKind::Inherits
                };
                edges.add(&name, &text(&clean), kind);
            }
            for dependency in get_dependencies(class) {
                edges.add(
                    &name,
                    &text(&strip_generic_args(&dependency)),
                    DependencyKind::Injects,
                );
            }
            for dependency in get_injected_dependencies(class) {
                edges.add(&name, &text(&dependency), DependencyKind::Injects);
            }
        }
        for found in get_structs(&file.ast) {
            for base in &found.base_types {
                edges.add(
                    &text(&found.name),
                    &text(&strip_generic_args(base)),
                    DependencyKind::Implements,
                );
            }
        }
    }

    let publishers = by_event(events, EventAction::Publish);
    let subscribers = by_event(events, EventAction::Subscribe);
    for (event, senders) in publishers {
        let receivers = subscribers
            .iter()
            .find(|(name, _)| *name == event)
            .map_or(&[][..], |(_, classes)| classes);
        for sender in senders {
            for receiver in receivers {
                if sender != *receiver {
                    edges.add(sender, receiver, DependencyKind::UsesEvent);
                }
            }
        }
    }
    edges.list
}
