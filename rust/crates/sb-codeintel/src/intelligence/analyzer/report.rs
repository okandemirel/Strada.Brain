//! `StradaAnalyzer.formatAnalysis`.

use sb_contracts::intelligence::strada_analyzer::{
    DependencyEdge, DependencyKind, EventAction, StradaProjectAnalysis,
};
use sb_js::number::number_to_string;

struct Lines(Vec<String>);

impl Lines {
    fn add(&mut self, line: impl Into<String>) {
        self.0.push(line.into());
    }

    fn heading<T>(&mut self, title: &str, items: &[T]) -> bool {
        if !items.is_empty() {
            self.add(format!("\n{title} ({}):", items.len()));
        }
        !items.is_empty()
    }
}

fn unique<'a>(names: &[&'a str]) -> String {
    let mut seen: Vec<&'a str> = Vec::new();
    for name in names {
        if !seen.contains(name) {
            seen.push(name);
        }
    }
    seen.join(", ")
}

/// The analysis as text for a message.
pub fn format_analysis(analysis: &StradaProjectAnalysis) -> String {
    let mut lines = Lines(vec![
        "Strada Project Analysis".to_owned(),
        "\u{2501}".repeat(40),
    ]);
    let line = number_to_string;

    if lines.heading("Modules", &analysis.modules) {
        for m in &analysis.modules {
            lines.add(format!("  {} ({})", m.name, m.class_name));
            lines.add(format!("    File: {}:{}", m.file_path, line(m.line_number)));
        }
    }
    if lines.heading("ECS Systems", &analysis.systems) {
        for s in &analysis.systems {
            lines.add(format!("  {} extends {}", s.name, s.base_class));
            lines.add(format!("    File: {}:{}", s.file_path, line(s.line_number)));
        }
    }
    if lines.heading("ECS Components", &analysis.components) {
        for c in &analysis.components {
            let readonly = if c.is_readonly { " (readonly)" } else { "" };
            lines.add(format!("  {}{readonly}", c.name));
            lines.add(format!("    File: {}:{}", c.file_path, line(c.line_number)));
        }
    }
    if lines.heading("DI Services", &analysis.services) {
        for s in &analysis.services {
            lines.add(format!(
                "  {} -> {}",
                s.interface_name, s.implementation_name
            ));
        }
    }
    if lines.heading("Entity Mediators", &analysis.mediators) {
        for m in &analysis.mediators {
            lines.add(format!("  {}<{}>", m.name, m.view_type));
            lines.add(format!("    File: {}:{}", m.file_path, line(m.line_number)));
        }
    }
    if lines.heading("Controllers", &analysis.controllers) {
        for c in &analysis.controllers {
            lines.add(format!("  {}<{}>", c.name, c.model_type));
        }
    }
    if lines.heading("Assembly Definitions", &analysis.asmdefs) {
        for a in &analysis.asmdefs {
            lines.add(format!("  {}", a.name));
            lines.add(format!("    File: {}", a.file_path));
            if !a.root_namespace.is_empty() {
                lines.add(format!("    Namespace: {}", a.root_namespace));
            }
            if !a.references.is_empty() {
                lines.add(format!("    References: {}", a.references.join(", ")));
            }
        }
    }
    if lines.heading("Prefabs", &analysis.prefabs) {
        for p in &analysis.prefabs {
            let count = p.script_guids.len();
            let scripts = if count > 0 {
                format!(" ({count} scripts)")
            } else {
                String::new()
            };
            lines.add(format!("  {}{scripts}", p.name));
            lines.add(format!("    File: {}", p.file_path));
        }
    }
    if lines.heading("Scenes", &analysis.scenes) {
        for s in &analysis.scenes {
            lines.add(format!(
                "  {} ({} root objects)",
                s.name,
                line(s.root_object_count)
            ));
            lines.add(format!("    File: {}", s.file_path));
        }
    }
    events(&mut lines, analysis);
    dependencies(&mut lines, &analysis.dependencies);
    summary(&mut lines, analysis);
    lines.0.join("\n")
}

fn events(lines: &mut Lines, analysis: &StradaProjectAnalysis) {
    if analysis.events.is_empty() {
        return;
    }
    lines.add(format!(
        "\nEventBus Usage ({} calls):",
        analysis.events.len()
    ));
    let mut by_type: Vec<(&str, Vec<&str>, Vec<&str>)> = Vec::new();
    for event in &analysis.events {
        let at = match by_type.iter().position(|e| e.0 == event.event_type) {
            Some(at) => at,
            None => {
                by_type.push((&event.event_type, Vec::new(), Vec::new()));
                by_type.len() - 1
            }
        };
        let Some(entry) = by_type.get_mut(at) else {
            continue;
        };
        if event.action == EventAction::Publish {
            entry.1.push(&event.class_name);
        } else {
            entry.2.push(&event.class_name);
        }
    }
    for (name, publishers, subscribers) in by_type {
        lines.add(format!("  {name}:"));
        if !publishers.is_empty() {
            lines.add(format!("    Publishers: {}", unique(&publishers)));
        }
        if !subscribers.is_empty() {
            lines.add(format!("    Subscribers: {}", unique(&subscribers)));
        }
    }
}

fn dependencies(lines: &mut Lines, edges: &[DependencyEdge]) {
    if edges.is_empty() {
        return;
    }
    lines.add(format!("\nDependency Graph ({} edges):", edges.len()));
    let mut by_type: Vec<(DependencyKind, Vec<&DependencyEdge>)> = Vec::new();
    for edge in edges {
        match by_type.iter_mut().find(|(kind, _)| *kind == edge.r#type) {
            Some((_, list)) => list.push(edge),
            None => by_type.push((edge.r#type, vec![edge])),
        }
    }
    for (kind, list) in by_type {
        lines.add(format!("  {} ({}):", kind.as_str(), list.len()));
        for edge in list.iter().take(20) {
            lines.add(format!("    {} \u{2192} {}", edge.from, edge.to));
        }
        if list.len() > 20 {
            lines.add(format!("    ... and {} more", list.len() - 20));
        }
    }
}

fn summary(lines: &mut Lines, analysis: &StradaProjectAnalysis) {
    lines.add(format!("\n{}", "\u{2501}".repeat(40)));
    let found = number_to_string(analysis.cs_file_count);
    lines.add(format!("C# Files: {found}"));
    // A file the scan never read is not counted as analyzed.
    lines.add(format!(
        "Files Analyzed: {} of {found}",
        number_to_string(analysis.analyzed_file_count)
    ));
    let skipped = &analysis.skipped_files;
    if !skipped.is_empty() {
        lines.add(format!("Files Skipped (not analyzed): {}", skipped.len()));
        for file in skipped.iter().take(10) {
            lines.add(format!("  {} \u{2014} {}", file.file_path, file.reason));
        }
        if skipped.len() > 10 {
            lines.add(format!("  ... and {} more", skipped.len() - 10));
        }
    }
    let at = sb_js::date::to_iso_string(analysis.analyzed_at).unwrap_or_default();
    let at = at.replace('T', " ");
    lines.add(format!(
        "Analyzed: {}",
        at.split('.').next().unwrap_or_default()
    ));
}
