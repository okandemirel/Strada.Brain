//! `agents/autonomy/constants.ts`: tool classification and input extraction. The sets are slices
//! in the order the original inserts them.

use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsError, template_string};

pub use sb_values::agents::autonomy::constants::OTHER_TREE_NOTE_PREFIX;
pub use sb_values::common::constants::WRITE_OPERATIONS;

/// Every Strada code generator the agent can be offered.
pub const STRADA_GENERATOR_TOOLS: &[&str] = &[
    "strada_create_module",
    "strada_create_component",
    "strada_create_mediator",
    "strada_create_system",
    "strada_create_service",
    "strada_create_controller",
    "strada_create_model",
    "strada_scaffold_feature",
];

/// Tools that mutate source files (subset of [`WRITE_OPERATIONS`]).
pub const MUTATION_TOOLS: &[&str] = &[
    "file_write",
    "file_edit",
    "file_delete",
    "file_rename",
    "file_create",
    "file_delete_directory",
    "shell_exec",
    "strada_create_module",
    "strada_create_component",
    "strada_create_mediator",
    "strada_create_system",
    "strada_create_service",
    "strada_create_controller",
    "strada_create_model",
    "strada_scaffold_feature",
    "unity_bind_sprite",
    "unity_place_prefab",
    "unity_generate_sprite",
    "unity_generate_mesh",
    "unity_generate_audio",
    "unity_scene_build",
];

/// The field the self-verification tracker reads first of a `null` input to `tool_name`, which
/// throws; `None` where it reads none. The conformance tracker runs after it and reads no other.
#[must_use]
pub fn tracking_field_of_null(tool_name: &str) -> Option<&'static str> {
    match tool_name {
        "batch_execute" => Some("operations"),
        "shell_exec" => Some("command"),
        name => MUTATION_TOOLS.contains(&name).then_some("path"),
    }
}

/// Mutations that are evidence of progress: every one but `shell_exec`.
pub const PROGRESS_MUTATION_TOOLS: &[&str] = &[
    "file_write",
    "file_edit",
    "file_delete",
    "file_rename",
    "file_create",
    "file_delete_directory",
    "strada_create_module",
    "strada_create_component",
    "strada_create_mediator",
    "strada_create_system",
    "strada_create_service",
    "strada_create_controller",
    "strada_create_model",
    "strada_scaffold_feature",
    "unity_bind_sprite",
    "unity_place_prefab",
    "unity_generate_sprite",
    "unity_generate_mesh",
    "unity_generate_audio",
    "unity_scene_build",
];

/// Tools that verify correctness.
pub const VERIFY_TOOLS: &[&str] = &[
    "dotnet_build",
    "dotnet_test",
    "csharp_symbol_search",
    "unity_console_read",
    "unity_console_analyze",
    "unity_verify_change",
    "unity_compile_status",
    "unity_compile_wait",
    "unity_fix_compile_loop",
    "unity_test_run",
    "unity_test_results",
    "unity_playmode_test",
    "unity_editmode_test",
    "unity_playmode_verify",
    "unity_playthrough",
    "unity_build_player",
    "unity_run_player",
    "unity_install_player",
];

/// File extensions that affect .NET compilation.
pub const COMPILABLE_EXT: &[&str] = &[".cs", ".csproj", ".sln", ".props", ".targets"];

/// Verification tools that inspect rather than run a check.
const INSPECTING_VERIFY_TOOLS: &[&str] = &[
    "csharp_symbol_search",
    "unity_console_read",
    "unity_console_analyze",
    "unity_test_results",
    "unity_test_list",
];

/// Verification tools whose success never says the code compiles or the tests pass.
pub const NON_MEASURING_VERIFY_TOOLS: &[&str] = &[
    "csharp_symbol_search",
    "unity_console_read",
    "unity_console_analyze",
    "unity_test_results",
    "unity_test_list",
    "unity_build_settings",
    "unity_install_player",
];

/// How deep `String(value)` of nested arrays goes before Node's stack is full.
const NAME_DEPTH: usize = 4_400;

/// The file path of a tool's input: `String(path ?? file ?? name ?? "")`.
pub fn extract_file_path(input: &Object) -> Result<String, JsError> {
    let named = ["path", "file", "name"].into_iter().find_map(|key| {
        input
            .get(key)
            .filter(|v| !matches!(v, Value::Null | Value::Undefined))
    });
    named.map_or_else(
        || Ok(String::new()),
        |value| template_string(value, &mut DepthGuard::new(NAME_DEPTH)),
    )
}

/// Every file path a tool's input names: both ends of a rename as well as the usual single path.
pub fn extract_file_paths(input: &Object) -> Result<Vec<String>, JsError> {
    let mut paths = vec![extract_file_path(input)?];
    for key in ["old_path", "new_path"] {
        if let Some(path) = input.get(key).and_then(Value::as_str) {
            paths.push(path.to_string_lossy());
        }
    }
    paths.retain(|p| !p.is_empty());
    Ok(paths)
}

/// Whether the path ends in an extension of [`COMPILABLE_EXT`]: the text from the last dot.
pub(crate) fn has_compilable_ext(file: &str) -> bool {
    file.rfind('.')
        .and_then(|dot| file.get(dot..))
        .is_some_and(|ext| COMPILABLE_EXT.contains(&ext))
}

/// The compilable files a Strada generator reports writing: by its result's metadata, else (not
/// for a refusal) by its text.
pub fn generator_written_files(
    output: &str,
    is_error: bool,
    metadata: Option<&Object>,
) -> Result<Vec<String>, JsError> {
    let listed: Vec<&[Value]> = ["createdFiles", "filesAffected"]
        .into_iter()
        .filter_map(|key| metadata?.get(key)?.as_array())
        .collect();
    let named: Vec<String> = if !listed.is_empty() {
        listed
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(sb_js::JsString::to_string_lossy))
            .collect()
    } else if is_error {
        Vec::new()
    } else {
        re!(r#"[\s,;'"`()]+"#, "u")
            .split(output)?
            .into_iter()
            .map(|word| word.trim_end_matches(['.', ':']).to_owned())
            .collect()
    };
    let mut files: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for file in named {
        if has_compilable_ext(&file) && seen.insert(file.clone()) {
            files.push(file);
        }
    }
    Ok(files)
}

pub fn is_verification_tool_name(tool_name: &str) -> bool {
    VERIFY_TOOLS.contains(&tool_name)
        || re!(
            r"(?:^|[_-])(build|test|check|verify|lint|typecheck|compile|playmode|editmode|smoke)(?:$|[_-])",
            "iu"
        )
        .test(tool_name)
        .unwrap_or(false)
}

/// A verification tool that runs a check rather than reading.
pub fn runs_verification_check(tool_name: &str) -> bool {
    is_verification_tool_name(tool_name) && !NON_MEASURING_VERIFY_TOOLS.contains(&tool_name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StallClass {
    Progress,
    Neutral,
    Reading,
}

impl StallClass {
    pub fn as_str(self) -> &'static str {
        match self {
            StallClass::Progress => "progress",
            StallClass::Neutral => "neutral",
            StallClass::Reading => "reading",
        }
    }
}

/// How one tool call counts toward the read-only stall. `read_only` is the registry metadata's.
pub fn stall_class_of(tool_name: &str, read_only: Option<bool>) -> StallClass {
    if PROGRESS_MUTATION_TOOLS.contains(&tool_name) {
        StallClass::Progress
    } else if is_verification_tool_name(tool_name) && !INSPECTING_VERIFY_TOOLS.contains(&tool_name)
    {
        StallClass::Neutral
    } else if tool_name.starts_with("unity_") && read_only == Some(false) {
        StallClass::Progress
    } else {
        StallClass::Reading
    }
}

/// Best-effort classification of a tool the allowlist does not know: its name reads like a
/// mutation, or its parameters pair a target with a payload.
pub fn looks_like_write_tool(tool_name: &str, input_schema: Option<&Value>) -> bool {
    let verb = re!(
        r"(^|_)(write|create|add|append|edit|update|modify|patch|delete|remove|rename|move|copy|save|generate|install|apply|format|fix|refactor|migrate|commit|push|exec|run|shell|bash)(_|$)",
        "i"
    );
    if verb.test(tool_name).unwrap_or(false) {
        return true;
    }
    let params: Vec<String> = input_schema
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .map(|p| p.keys().map(sb_js::JsString::to_string_lossy).collect())
        .unwrap_or_default();
    let has_target = params.iter().any(|p| {
        re!(r"^(path|file|file_path|filePath|filename|target)$", "i")
            .test(p)
            .unwrap_or(false)
    });
    let has_payload = params.iter().any(|p| {
        [
            "content", "contents", "text", "body", "data", "patch", "diff",
        ]
        .contains(&sb_js::to_lower_case(p).as_str())
    });
    has_target && has_payload
}
