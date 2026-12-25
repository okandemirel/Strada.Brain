//! `agents/prompt-targets.ts`: the files and project paths a prompt names.

use sb_js::{JsError, JsString, len16};

use super::autonomy::constants::COMPILABLE_EXT;
use super::autonomy::review_text::{join, js, trim};

#[derive(Clone, Copy, PartialEq, Eq)]
enum PromptTargetKind {
    EphemeralRoot,
    Compilable,
    NonCompilableFile,
    ProjectPath,
    Unknown,
}

const PROJECT_ROOTS: &[&str] = &[
    "Assets",
    "Packages",
    "ProjectSettings",
    "Temp",
    "Library",
    "Logs",
    "Resources",
];
const EPHEMERAL_ROOTS: &[&str] = &["Temp", "Library", "Logs"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptTargetProfile {
    pub targets: Vec<JsString>,
    pub has_explicit_targets: bool,
    pub is_bounded_target_set: bool,
    pub has_ephemeral_root_target: bool,
    pub all_targets_non_compilable: bool,
    pub has_compilable_target: bool,
}

/// How many targets a prompt is read for where the caller names no number.
pub const TARGET_LIMIT: usize = 6;

pub fn extract_prompt_targets(prompt: &JsString, limit: usize) -> Result<Vec<JsString>, JsError> {
    let trimmed = trim(prompt);
    let input = trimmed.to_string_lossy();
    let units = |from: usize, len: usize| {
        JsString::from_units(
            trimmed
                .units()
                .get(from..from + len)
                .unwrap_or_default()
                .to_vec(),
        )
    };
    let patterns = [
        (re!(r"`([^`]+)`", "g"), 1),
        (
            re!(
                r#"\b(?:Assets|Packages|ProjectSettings|Temp|Library|Logs|Resources)\b(?:\/[^\s`"'.,;:!?()]+)*"#,
                "g"
            ),
            0,
        ),
        (
            re!(
                r"\b[\w.-]+\.(?:cs|md|json|txt|asset|meta|prefab|unity|asmdef|ts|tsx|js|jsx|py|sh|log|tmp)\b",
                "g"
            ),
            0,
        ),
    ];
    let mut matches: Vec<JsString> = Vec::new();
    for (pattern, group) in patterns {
        for found in pattern.all(&input)? {
            let Some(text) = crate::re::group(&found, group) else {
                continue;
            };
            // Group 1 opens one unit after the match: the backtick.
            let value = trim(&units(found.index + group, len16(&text)));
            if !value.is_empty() && !matches.contains(&value) {
                matches.push(value);
            }
        }
    }
    matches.truncate(limit);
    Ok(matches)
}

pub fn analyze_prompt_targets(
    prompt: &JsString,
    limit: usize,
) -> Result<PromptTargetProfile, JsError> {
    let targets = extract_prompt_targets(prompt, limit)?;
    let kinds: Vec<PromptTargetKind> = targets.iter().map(classify).collect();
    let has_compilable_target = kinds.contains(&PromptTargetKind::Compilable);
    Ok(PromptTargetProfile {
        has_explicit_targets: !targets.is_empty(),
        is_bounded_target_set: !targets.is_empty() && targets.len() <= 3,
        has_ephemeral_root_target: kinds.contains(&PromptTargetKind::EphemeralRoot),
        all_targets_non_compilable: !targets.is_empty() && !has_compilable_target,
        has_compilable_target,
        targets,
    })
}

pub fn build_explicit_target_execution_directive(prompt: &JsString) -> Result<JsString, JsError> {
    let profile = analyze_prompt_targets(prompt, TARGET_LIMIT)?;
    if !profile.has_explicit_targets {
        return Ok(JsString::new());
    }
    let mut lines: Vec<JsString> = vec![
        "## Execution Priority".into(),
        js!("The user named explicit targets: ", join(&profile.targets, ", ")),
        "Act on those exact targets before any broader repository audit or exploratory inspection.".into(),
        "Preserve project-relative paths exactly as written. Do not reinterpret project paths like `Temp/...` as absolute OS paths like `/tmp/...` unless the user explicitly asked for an absolute path.".into(),
        "When the request is a small direct file operation on a named target, use tools on that target immediately instead of starting with broad project analysis.".into(),
        "Do not stop on a plan, checklist, or progress memo after a direct target operation. Execute the target action, then return the concrete outcome for that exact target.".into(),
    ];
    if profile.has_ephemeral_root_target && profile.all_targets_non_compilable {
        lines.push("These targets are project-local ephemeral artifacts. Do not widen verification to repository-wide build, test, or quality checks unless you also changed compilable source/config files.".into());
        lines.push("For ephemeral target tasks, verify completion by observing the exact target operation and surfacing the concrete result.".into());
    }
    Ok(join(&lines, "\n"))
}

/// The directive for a request that creates something and names no target; `""` otherwise.
pub fn build_creation_execution_directive(prompt: &JsString) -> Result<JsString, JsError> {
    if analyze_prompt_targets(prompt, TARGET_LIMIT)?.has_explicit_targets
        || !re!(
            r"\b(?:yap|yaz|kur|olu[sş]tur|geli[sş]tir|ekle|build|create|develop|implement|write|scaffold|generate|add)\b",
            "i"
        )
        .test(&prompt.to_string_lossy())?
    {
        return Ok(JsString::new());
    }
    Ok([
        "## Execution Priority",
        "This request creates something that does not exist yet. The deliverable is new source files, not a plan or an assessment.",
        "Read only what you need to match the existing project's conventions — a few targeted reads, not a repository audit.",
        "Do not run repository-wide analysis, architecture validation, or quality gates against code you have not written yet; there is nothing there to validate.",
        "Create the files first, then verify. If you have inspected the project and still written nothing, write the first file now.",
    ]
    .join("\n")
    .as_str()
    .into())
}

pub fn should_defer_raw_boundary_for_direct_target(
    prompt: &JsString,
    touched_file_count: usize,
    has_compilable_changes: bool,
) -> Result<bool, JsError> {
    let profile = analyze_prompt_targets(prompt, TARGET_LIMIT)?;
    if !profile.has_explicit_targets || !profile.is_bounded_target_set {
        return Ok(false);
    }
    if !profile.has_ephemeral_root_target
        || !profile.all_targets_non_compilable
        || profile.has_compilable_target
    {
        return Ok(false);
    }
    Ok(touched_file_count > 0 && !has_compilable_changes)
}

fn classify(target: &JsString) -> PromptTargetKind {
    let normalized = trim(target).to_string_lossy().replace('\\', "/");
    if normalized.is_empty() {
        return PromptTargetKind::Unknown;
    }
    let root = normalized.split('/').next().unwrap_or("");
    if EPHEMERAL_ROOTS.contains(&root) {
        return PromptTargetKind::EphemeralRoot;
    }
    match extension(&normalized) {
        Some(ext) if COMPILABLE_EXT.contains(&ext.as_str()) => PromptTargetKind::Compilable,
        Some(_) => PromptTargetKind::NonCompilableFile,
        None if PROJECT_ROOTS.contains(&root) => PromptTargetKind::ProjectPath,
        None => PromptTargetKind::Unknown,
    }
}

fn extension(target: &str) -> Option<String> {
    let name = target.rsplit(['/', '\\']).next().unwrap_or("");
    let dot = name.rfind('.')?;
    let (stem, ext) = name.split_at_checked(dot)?;
    (!stem.is_empty() && ext != ".").then(|| sb_js::to_lower_case(ext))
}
