//! What the guard learns from the run's tool calls.

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};

use crate::agents::autonomy::constants::{
    MUTATION_TOOLS, STRADA_GENERATOR_TOOLS, extract_file_paths, generator_written_files,
    has_compilable_ext,
};
use crate::agents::autonomy::executed_tools::{ExecutedToolCall, expand_executed_tool_calls};
use crate::text::{read_utf8, resolve};

use super::project_fs::{
    is_art_source_file, is_inside_assets, is_renderable_file, log_guard_write, module_root_for,
    module_roots_in,
};
use super::{Error, StradaConformanceGuard, is_inside_framework_path};

const AUTHORITATIVE_SOURCE_TOOLS: &[&str] = &[
    "file_read",
    "grep_search",
    "glob_search",
    "code_search",
    "shell_exec",
    "vault_search",
];

/// Tools that actually run the game rather than inspect it.
const PLAYMODE_VERIFICATION_TOOLS: &[&str] = &["unity_playmode_verify", "unity_playthrough"];

/// Tools that answer what art the user already owns.
const OWNED_ASSET_SEARCH_TOOLS: &[&str] = &["unity_my_assets_cloud"];

/// C# that calls into the framework.
fn uses_framework_api(source: &str) -> Result<bool, JsError> {
    re!(
        r"\busing\s+(?:static\s+)?Strada\.(?:Core|Modules)\b|\bStrada\.(?:Core|Modules)\.[A-Za-z_]",
        ""
    )
    .test(source)
}

/// The paths a `vault_search` answer cites, lower-cased.
fn vault_hit_paths(output: &str) -> Result<Vec<String>, JsError> {
    Ok(re!(r"^--- \[\d+\] (.+?):\d+-\d+ \(vault=", "gm")
        .all(output)?
        .iter()
        .filter_map(|m| crate::re::group(m, 1))
        .map(|path| sb_js::to_lower_case(&path).replace('\\', "/"))
        .collect())
}

pub(super) fn has_authoritative_source(deps: Option<&StradaDepsStatus>) -> bool {
    deps.is_some_and(|d| d.core_installed || d.modules_installed || d.mcp_installed)
}

fn stringify_input(input: &Object) -> Result<String, JsError> {
    Ok(sb_js::to_lower_case(&json::stringify(&Value::Object(
        input.clone(),
    ))?))
}

/// The framework paths the dependencies name, those that hold something.
pub(super) fn framework_paths(deps: Option<&StradaDepsStatus>) -> Vec<String> {
    let Some(deps) = deps else {
        return Vec::new();
    };
    [
        deps.core_path.as_ref().map(JsString::to_string_lossy),
        deps.modules_path.as_ref().map(JsString::to_string_lossy),
        deps.mcp_path.clone(),
    ]
    .into_iter()
    .flatten()
    .filter(|p| !p.is_empty())
    .collect()
}

impl StradaConformanceGuard {
    pub fn track_prompt(&self, _prompt: &str) {}

    pub fn track_tool_call(
        &self,
        tool_name: &str,
        input: &Object,
        is_error: bool,
        output: &JsString,
        metadata: Option<&Object>,
    ) -> Result<(), Error> {
        self.state.borrow_mut().generation += 1;
        if !has_authoritative_source(self.deps.as_ref()) {
            return Ok(());
        }
        let result = ToolResult {
            tool_call_id: "strada-conformance".to_owned(),
            content: output.clone(),
            is_error: Some(is_error),
            metadata: metadata.cloned(),
        };
        for call in expand_executed_tool_calls(tool_name, input, &result) {
            // Only a call that was not expanded out of a batch carries its own metadata.
            let own = metadata.filter(|_| call.tool_name == tool_name);
            self.track_executed(&call, own)?;
        }
        Ok(())
    }

    fn track_executed(
        &self,
        call: &ExecutedToolCall,
        metadata: Option<&Object>,
    ) -> Result<(), Error> {
        let name = call.tool_name.as_str();
        {
            let mut state = self.state.borrow_mut();
            state.tool_calls_seen += 1;
            // Tracked whether it matched anything or not, passed or failed.
            if OWNED_ASSET_SEARCH_TOOLS.contains(&name) {
                state.searched_owned_assets = true;
            }
            if PLAYMODE_VERIFICATION_TOOLS.contains(&name) {
                state.attempted_playmode_verification = true;
            }
        }

        if STRADA_GENERATOR_TOOLS.contains(&name) {
            self.state.borrow_mut().generator_failed = call.is_error;
            if !call.is_error {
                self.track_generated(call, metadata)?;
            }
            return Ok(());
        }

        // Both ends of a rename are this run's work.
        let written = if !call.is_error && MUTATION_TOOLS.contains(&name) {
            extract_file_paths(&call.input)?
        } else {
            Vec::new()
        };
        for file in &written {
            self.track_write(call, file)?;
        }

        if call.is_error || !AUTHORITATIVE_SOURCE_TOOLS.contains(&name) {
            return Ok(());
        }
        let normalized_input = stringify_input(&call.input)?;
        let mut hints: Vec<String> = framework_paths(self.deps.as_ref())
            .iter()
            .map(|p| sb_js::to_lower_case(p))
            .collect();
        hints.extend(["strada.core", "strada.modules", "strada.mcp"].map(str::to_owned));
        let cites = |text: &str| hints.iter().any(|hint| text.contains(hint.as_str()));
        if cites(&normalized_input)
            // A search the vault answered from a framework package is a look at the source.
            || (name == "vault_search"
                && vault_hit_paths(&call.output.to_string_lossy())?
                    .iter()
                    .any(|p| cites(p)))
        {
            self.state.borrow_mut().consulted_authoritative_source = true;
        }
        Ok(())
    }

    fn track_generated(
        &self,
        call: &ExecutedToolCall,
        metadata: Option<&Object>,
    ) -> Result<(), Error> {
        let output = call.output.to_string_lossy();
        let mut written: Vec<String> = extract_file_paths(&call.input)?
            .into_iter()
            .filter(|f| has_compilable_ext(f))
            .collect();
        written.extend(generator_written_files(&output, call.is_error, metadata)?);
        for file in &written {
            let key = self.write_key(file);
            self.state.borrow_mut().generated_files.insert(key);
            if let Some(root) = module_root_for(file)? {
                self.state.borrow_mut().touched_module_roots.add(root);
            }
        }
        // Read the roots out of what the tool reports it created.
        for root in module_roots_in(&output)? {
            self.state.borrow_mut().touched_module_roots.add(root);
        }
        self.state.borrow_mut().wrote_project_code = true;
        Ok(())
    }

    fn track_write(&self, call: &ExecutedToolCall, file: &str) -> Result<(), Error> {
        let name = call.tool_name.as_str();
        if file.is_empty() {
            return Ok(());
        }
        let inside_assets = is_inside_assets(file);
        if inside_assets && is_art_source_file(file) {
            let art = file.replace('\\', "/");
            self.state.borrow_mut().authored_art_files.add(art);
            log_guard_write(name, file);
        }
        if inside_assets && is_renderable_file(file) {
            let renderable = file.replace('\\', "/");
            self.state
                .borrow_mut()
                .touched_renderable_files
                .add(renderable);
            log_guard_write(name, file);
        }
        if !has_compilable_ext(file) {
            return Ok(());
        }
        if let Some(root) = module_root_for(file)? {
            self.state.borrow_mut().touched_module_roots.add(root);
        }
        if inside_assets {
            self.state.borrow_mut().wrote_project_code = true;
        }
        if let Some(project) = self.project_path() {
            let resolved = resolve(&[project, file]);
            self.state.borrow_mut().written_sources.insert(resolved);
        }
        log_guard_write(name, file);
        // Game code written against the framework's API is what the review is for.
        if self.options.framework_paths_only == Some(false)
            || is_inside_framework_path(file, self.deps.as_ref())
            || (inside_assets && self.writes_framework_api(&call.input, file)?)
        {
            let key = self.write_key(file);
            self.state.borrow_mut().framework_writes.insert(key);
        }
        Ok(())
    }

    /// Whether a write leaves game code that uses Strada.Core or Strada.Modules: by the text it
    /// wrote, else by the file on disk.
    fn writes_framework_api(&self, input: &Object, file_path: &str) -> Result<bool, Error> {
        let written = ["content", "new_string"]
            .iter()
            .filter_map(|key| input.get(*key).and_then(Value::as_str))
            .map(JsString::to_string_lossy)
            .collect::<Vec<_>>()
            .join("\n");
        if uses_framework_api(&written)? {
            return Ok(true);
        }
        let Some(project) = self.project_path() else {
            return Ok(false);
        };
        Ok(read_utf8(&resolve(&[project, file_path]))
            .ok()
            .is_some_and(|text| uses_framework_api(&text).unwrap_or(false)))
    }

    /// Did this run write the file at this resolved path?
    pub(super) fn wrote(&self, file: &str) -> bool {
        self.state
            .borrow()
            .written_sources
            .contains(&resolve(&[file]))
    }

    /// One spelling per file, so a generator's relative path and an edit's absolute one meet.
    fn write_key(&self, file_path: &str) -> String {
        match self.project_path() {
            Some(project) => resolve(&[project, file_path]),
            None => file_path.replace('\\', "/"),
        }
    }

    pub fn needs_conformance_review(&self) -> bool {
        if self.options.enabled == Some(false) {
            return false;
        }
        let state = self.state.borrow();
        has_authoritative_source(self.deps.as_ref())
            && !state.consulted_authoritative_source
            && (state.generator_failed
                || state
                    .framework_writes
                    .iter()
                    .any(|file| !state.generated_files.contains(file)))
    }
}
