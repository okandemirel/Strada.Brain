//! The current project, the cached analysis and the project/world memory section.

use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_js::date::to_iso_string;
use sb_js::number::number_to_string;
use sb_js::{JsString, slice16, to_lower_case, trim};
use sb_learning::learning::project_scope::create_project_scope_fingerprint;

use crate::error::PromptError;
use crate::js;

/// The "Current Project" section.
pub fn build_project_context(project_path: &str) -> String {
    format!(
        "
## Current Project
Project path: {project_path}
- Treat this path as the active project root unless the user explicitly switches projects.
- This path wins over any other. If the task, the instructions or the request name a different absolute path for this project, that path is stale — you may be working in a checkout of it, and your work only exists in the tree above. Reading or building the other one shows you a project without your changes.
- The rule covers shell commands as much as file tools: anything that compiles, builds, verifies or inspects the project — a Unity -projectPath, a dotnet build, a grep — must be pointed at the path above. A clean compile from anywhere else is not evidence about your work.
- For exact file facts (for example version numbers, package names, ports, line counts, env keys), verify by reading/searching the file instead of inferring from nearby files.
- If the exact file/path does not exist, say that clearly instead of guessing from the closest match.
- If multiple files could match the request, say that and disambiguate before stating a precise fact.
"
    )
}

fn section<T>(lines: &mut Vec<String>, title: &str, items: &[T], line: impl Fn(&T) -> String) {
    if !items.is_empty() {
        lines.push(format!("\n{title} ({}):", items.len()));
        lines.extend(items.iter().map(line));
    }
}

/// The cached project analysis as prompt text.
pub fn build_analysis_summary(analysis: &StradaProjectAnalysis) -> Result<String, PromptError> {
    let mut lines = vec!["\n## Cached Project Analysis".to_owned()];
    section(&mut lines, "Modules", &analysis.modules, |m| {
        format!("  - {} ({})", m.name, m.file_path)
    });
    section(&mut lines, "Systems", &analysis.systems, |s| {
        format!("  - {} : {} ({})", s.name, s.base_class, s.file_path)
    });
    section(&mut lines, "Components", &analysis.components, |c| {
        let readonly = if c.is_readonly { " (readonly)" } else { "" };
        format!("  - {}{readonly}", c.name)
    });
    section(&mut lines, "Services", &analysis.services, |s| {
        format!("  - {} → {}", s.interface_name, s.implementation_name)
    });
    section(&mut lines, "Mediators", &analysis.mediators, |m| {
        format!("  - {}<{}>", m.name, m.view_type)
    });
    let at = to_iso_string(analysis.analyzed_at).ok_or(PromptError::InvalidTime)?;
    lines.push(format!("\nAnalyzed at: {at}"));
    lines.push(format!(
        "Total C# files: {}",
        number_to_string(analysis.cs_file_count)
    ));
    Ok(lines.join("\n") + "\n")
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectWorldMemorySection {
    pub content: String,
    pub content_hashes: Vec<String>,
    pub summary: String,
    /// Cut at 220 units, which can split a pair.
    pub fingerprint: JsString,
}

pub fn build_project_world_memory_section(
    project_path: &str,
    analysis: Option<&StradaProjectAnalysis>,
) -> Result<ProjectWorldMemorySection, PromptError> {
    let mut lines = vec![
        "## Project/World Memory".to_owned(),
        format!("Active project root: {project_path}"),
        "Treat this as durable project context. Use it to stay grounded in the real repo structure and cached world facts.".to_owned(),
    ];
    let mut content_hashes = vec![project_path.to_owned()];
    let details = build_project_world_details(analysis);
    let mut summary = format!("root={project_path}");
    for detail in &details {
        summary.push_str(" | ");
        summary.push_str(detail);
    }
    // The root is folded as the artifact scope gate folds it.
    let mut joined =
        create_project_scope_fingerprint(Some(project_path)).unwrap_or_else(|| "root".into());
    joined.push_str(" ");
    joined.push_str(&normalize_project_world_fingerprint(&details.join(" | "))?);
    let fingerprint = js::trim(&joined).slice(0, Some(220));

    match analysis {
        Some(analysis) => {
            let text = build_analysis_summary(analysis)?;
            let text = trim(&text).to_owned();
            lines.push(String::new());
            lines.push(text.clone());
            content_hashes.push(text);
        }
        None => {
            lines.push(String::new());
            lines.push("No cached project analysis is currently available. If precise architecture facts are needed, inspect the repo or run project analysis before claiming them.".to_owned());
        }
    }

    Ok(ProjectWorldMemorySection {
        content: lines.join("\n") + "\n",
        content_hashes,
        summary,
        fingerprint,
    })
}

fn build_project_world_details(analysis: Option<&StradaProjectAnalysis>) -> Vec<String> {
    let Some(analysis) = analysis else {
        return vec!["analysis=unavailable".to_owned()];
    };
    let mut parts = Vec::new();
    let modules: Vec<&str> = analysis
        .modules
        .iter()
        .take(4)
        .map(|m| m.name.as_str())
        .filter(|n| !n.is_empty())
        .collect();
    if !modules.is_empty() {
        parts.push(format!("modules={}", modules.join(",")));
    }
    parts.push(format!("systems={}", analysis.systems.len()));
    parts.push(format!("services={}", analysis.services.len()));
    parts.push(format!("components={}", analysis.components.len()));
    if !analysis.scenes.is_empty() {
        // A scene is an object: `join` writes each as an object is written.
        let scenes = vec!["[object Object]"; analysis.scenes.len().min(3)];
        parts.push(format!("scenes={}", scenes.join(",")));
    }
    parts
}

fn normalize_project_world_fingerprint(text: &str) -> Result<String, PromptError> {
    let lower = JsString::from(to_lower_case(text));
    let spaced = js::replace(&js::re("[^a-z0-9]+", "g")?, &lower, " ")?.to_string_lossy();
    Ok(slice16(trim(&spaced), 0, Some(220)).into_owned())
}
