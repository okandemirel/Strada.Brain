//! What a run still owes a verification.

use std::collections::HashSet;

use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::supervisor::supervisor_types::{
    ReviewSeverity, VerificationStatus, WorkerRunResult, WorkerRunStatus,
};
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::super::constants::{MUTATION_TOOLS, NON_MEASURING_VERIFY_TOOLS, has_compilable_ext};
use super::super::executed_tools::{ExecutedToolCall, expand_executed_tool_calls};
use super::build_board::{self, Published};
use super::mutation_detector::{
    affects_compilation, command_of, is_verification_tool, looks_like_test_file, mutated_files,
};
use super::shell_classifier::{ShellRun, shell_exited_non_zero, shell_verification};
use super::verdict::{
    ConclusiveOptions, TestRecord, UNITY_TEST_RECORD_TOOLS, no_test_ran_line,
    output_reports_failure, runs_tests, unity_test_record_verdict, verification_is_conclusive,
    verifier_never_ran,
};

/// Console-error rounds after which the unity-console gate stops asking.
pub const MAX_UNITY_ERROR_ATTEMPTS: u32 = 10;
pub(super) const MAX_TEST_RUN_ATTEMPTS: u32 = 3;
pub(super) const MAX_BUILD_GATE_EMISSIONS: u32 = 10;

/// Tools whose output carries the Unity console's errors.
const CONSOLE_REPORTING_TOOLS: &[&str] = &[
    "unity_verify_change",
    "unity_compile_status",
    "unity_compile_wait",
    "unity_console_read",
    "unity_console_analyze",
];

#[derive(Clone, Debug, PartialEq)]
pub struct VerificationState {
    pub pending_files: Vec<String>,
    pub touched_files: Vec<String>,
    pub has_compilable_changes: bool,
    pub last_build_ok: Option<bool>,
    pub last_verification_at: Option<f64>,
    pub unity_console_errors: Vec<JsString>,
    pub unity_error_resolution_attempts: u32,
    /// The compile gate stopped asking while compilable changes are still unverified.
    pub build_gate_exhausted: bool,
}

/// A `Set` of paths, in insertion order.
#[derive(Default)]
pub(super) struct PathSet {
    pub(super) order: Vec<String>,
    seen: HashSet<String>,
}

impl PathSet {
    fn add(&mut self, path: &str) {
        if self.seen.insert(path.to_owned()) {
            self.order.push(path.to_owned());
        }
    }

    fn clear(&mut self) {
        self.order.clear();
        self.seen.clear();
    }
}

/// The last verifier call that measured nothing, while no verdict has come since.
pub(super) struct Unmeasured {
    pub(super) tool: String,
    pub(super) detail: JsString,
    pub(super) never_ran: bool,
}

pub struct SelfVerification {
    pub(super) pending_files: PathSet,
    touched_files: PathSet,
    pub(super) has_compilable_changes: bool,
    pub(super) last_build_ok: Option<bool>,
    last_verification_at: Option<f64>,
    pub(super) unity_console_errors: Vec<JsString>,
    pub(super) unity_error_resolution_attempts: u32,
    /// Test files changed since a tool last ran tests.
    pub(super) pending_test_files: PathSet,
    test_run_attempts: u32,
    /// A test run reported failures and no later run has passed.
    failing_test_run: bool,
    publish_key: u64,
    /// How many times the compile gate was raised without a clean pass since.
    pub(super) build_gate_emissions: u32,
    clean_verdicts: u32,
    pub(super) unmeasured: Option<Unmeasured>,
}

impl Default for SelfVerification {
    fn default() -> Self {
        Self::new()
    }
}

/// The child's own output, or the whole result's where it has none.
fn body_of<'a>(call: &'a ExecutedToolCall, result: &'a ToolResult) -> &'a JsString {
    if call.output.is_empty() {
        &result.content
    } else {
        &call.output
    }
}

impl SelfVerification {
    pub fn new() -> Self {
        Self {
            pending_files: PathSet::default(),
            touched_files: PathSet::default(),
            has_compilable_changes: false,
            last_build_ok: None,
            last_verification_at: None,
            unity_console_errors: Vec::new(),
            unity_error_resolution_attempts: 0,
            pending_test_files: PathSet::default(),
            test_run_attempts: 0,
            failing_test_run: false,
            publish_key: build_board::next_key(),
            build_gate_emissions: 0,
            clean_verdicts: 0,
            unmeasured: None,
        }
    }

    /// Retire this verifier's process-wide publication.
    pub fn dispose(&self) {
        build_board::retire(self.publish_key);
    }

    /// Track a tool execution.
    pub fn track(
        &mut self,
        tool_name: &str,
        input: &Object,
        result: &ToolResult,
    ) -> Result<(), JsError> {
        for call in expand_executed_tool_calls(tool_name, input, result) {
            let name = call.tool_name.as_str();
            if MUTATION_TOOLS.contains(&name) {
                // Only a call that was not expanded out of a batch carries its own metadata.
                let metadata = result.metadata.as_ref().filter(|_| name == tool_name);
                for file in mutated_files(&call, metadata)? {
                    self.pending_files.add(&file);
                    self.touched_files.add(&file);
                    if affects_compilation(name, &file)? {
                        self.has_compilable_changes = true;
                        // A clean compile describes the tree it compiled, not this one.
                        self.last_build_ok = None;
                    }
                    if looks_like_test_file(&file)? {
                        self.pending_test_files.add(&file);
                    }
                }
            }

            // Before the verification block, which leaves early for an inspection.
            if CONSOLE_REPORTING_TOOLS.contains(&name) {
                self.parse_unity_console_errors(body_of(&call, result))?;
            }

            if is_verification_tool(name, &call.input)? {
                self.track_verification(tool_name, &call, result)?;
            }
        }
        Ok(())
    }

    fn track_verification(
        &mut self,
        outer_tool: &str,
        call: &ExecutedToolCall,
        result: &ToolResult,
    ) -> Result<(), JsError> {
        let name = call.tool_name.as_str();
        let body_text = body_of(call, result);
        let body = body_text.to_string_lossy();
        let command = command_of(&call.input);
        let test_record = if UNITY_TEST_RECORD_TOOLS.contains(&name) {
            unity_test_record_verdict(&body)?
        } else {
            None
        };
        let test_run = runs_tests(name, command.as_deref())?;
        let body_reports_failure = test_record == Some(TestRecord::Failed)
            || output_reports_failure(name, &body, test_run)?;
        // A red test record is a failing test run, whichever tool returned it.
        if test_record == Some(TestRecord::Failed) {
            self.failing_test_run = true;
        }
        // An inspection is not a verification.
        if NON_MEASURING_VERIFY_TOOLS.contains(&name) {
            return Ok(());
        }
        // A verifier that never ran has no verdict. A batch's metadata is not this child's.
        let own_metadata = result
            .metadata
            .as_ref()
            .filter(|_| outer_tool != "batch_execute");
        if call.is_error && !body_reports_failure && verifier_never_ran(&body, own_metadata)? {
            if runs_tests(name, command.as_deref())? {
                self.test_run_attempts += 1;
            }
            self.unmeasured = Some(Unmeasured {
                tool: name.to_owned(),
                detail: body_text.clone(),
                never_ran: true,
            });
            return Ok(());
        }
        // A result that says nothing settles nothing.
        let shell = name == "shell_exec";
        let needs_verdict =
            shell && shell_verification(command.as_deref().unwrap_or(""))? == ShellRun::Maybe;
        let no_test_ran = if test_run && !body_reports_failure {
            no_test_ran_line(&body)?
        } else {
            None
        };
        let conclusive = test_record == Some(TestRecord::Failed)
            || (test_record != Some(TestRecord::Unmeasured)
                && no_test_ran.is_none()
                && ((needs_verdict && body_reports_failure)
                    || verification_is_conclusive(
                        &body,
                        ConclusiveOptions {
                            shell,
                            needs_verdict,
                        },
                    )?));
        if !call.is_error && !conclusive {
            self.unmeasured = Some(Unmeasured {
                tool: name.to_owned(),
                detail: no_test_ran.map_or_else(|| body_text.clone(), |l| l.as_str().into()),
                never_ran: false,
            });
            return Ok(());
        }
        self.unmeasured = None;
        // Acceptance is not proof: a verifier that exited non-zero has not passed.
        let exited_non_zero = match result.metadata.as_ref().and_then(|m| m.get("exitCode")) {
            Some(Value::Number(code)) => *code != 0.0,
            _ if shell => shell_exited_non_zero(
                &call.output.to_string_lossy(),
                &result.content.to_string_lossy(),
                result.metadata.as_ref(),
                command.as_deref(),
            )?,
            _ => false,
        };
        let ok = !call.is_error && !body_reports_failure && !exited_non_zero;
        self.last_build_ok = Some(ok);
        self.last_verification_at = Some(sb_rt::date_now());
        build_board::publish(
            self.publish_key,
            Published {
                last_build_ok: ok,
                has_compilable_changes: self.has_compilable_changes,
                pending_files: self.pending_files.order.clone(),
                at: sb_rt::date_now(),
            },
        );
        if ok {
            self.pending_files.clear();
            self.has_compilable_changes = false;
            self.build_gate_emissions = 0;
        }
        // A compile is not a test run.
        if runs_tests(name, command.as_deref())? {
            // The cap counts runs that did not pass since the last one that did.
            self.test_run_attempts = if ok { 0 } else { self.test_run_attempts + 1 };
            if ok {
                self.pending_test_files.clear();
                self.failing_test_run = false;
            } else {
                self.failing_test_run = true;
            }
        }
        if ok && !self.needs_verification() {
            self.clean_verdicts += 1;
        }
        Ok(())
    }

    /// How many verifiers ran, passed and left nothing unverified.
    pub fn get_clean_verdict_count(&self) -> u32 {
        self.clean_verdicts
    }

    /// The unrun-test debt and the last test run's redness, which the original's tests read off
    /// the private members.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn test_run_debts(&self) -> (bool, bool) {
        (self.has_unrun_tests(), self.failing_test_run)
    }

    /// Whether verification is needed before exit.
    pub fn needs_verification(&self) -> bool {
        (self.has_compilable_changes
            && self.last_build_ok != Some(true)
            && self.build_gate_emissions < MAX_BUILD_GATE_EMISSIONS)
            || self.has_unresolved_unity_errors()
            || self.has_unrun_tests()
            || self.has_failing_test_run()
    }

    /// The compile gate has spent its asks and the debt is still there.
    pub fn build_gate_exhausted(&self) -> bool {
        self.has_compilable_changes
            && self.last_build_ok != Some(true)
            && self.build_gate_emissions >= MAX_BUILD_GATE_EMISSIONS
    }

    pub(super) fn has_failing_test_run(&self) -> bool {
        self.failing_test_run && self.test_run_attempts < MAX_TEST_RUN_ATTEMPTS
    }

    pub(super) fn has_unrun_tests(&self) -> bool {
        !self.pending_test_files.order.is_empty() && self.test_run_attempts < MAX_TEST_RUN_ATTEMPTS
    }

    /// Whether there are unresolved Unity console errors.
    pub fn has_unresolved_unity_errors(&self) -> bool {
        !self.unity_console_errors.is_empty()
            && self.unity_error_resolution_attempts < MAX_UNITY_ERROR_ATTEMPTS
    }

    fn parse_unity_console_errors(&mut self, content: &JsString) -> Result<(), JsError> {
        let mut seen = HashSet::new();
        let mut errors: Vec<JsString> = Vec::new();
        for source in [
            r"^.*error\s+CS\d+:.*$",
            r"^.*CompilerError:.*$",
            r"^.*\(\d+,\d+\):\s*error\b.*$",
        ] {
            let mut pattern = sb_js::Regex::new(source, "gim")?;
            while let Some(found) = pattern.engine().try_exec(content.units())? {
                let line = found.group(content.units(), 0).unwrap_or_default();
                let line = sb_js::trim_units(line);
                if !line.is_empty() {
                    let line = sanitize_prompt_injection(JsString::from_units(line.to_vec()))?;
                    if seen.insert(line.units().to_vec()) {
                        errors.push(line);
                    }
                }
            }
        }

        if !errors.is_empty() {
            // Only new errors count, so two tools reporting the same pass count once.
            if errors != self.unity_console_errors {
                self.unity_error_resolution_attempts += 1;
            }
            self.unity_console_errors = errors;
            return Ok(());
        }
        let text = content.to_string_lossy();
        // "0 errors" as a count of its own: "10 errors" contains it.
        if re!(r"(?<!\d)0 errors\b", "u").test(&text)?
            || [
                "Build succeeded",
                "Compilation successful",
                "Compile succeeded",
                "No errors",
            ]
            .iter()
            .any(|signal| text.contains(signal))
        {
            self.unity_console_errors.clear();
            self.unity_error_resolution_attempts = 0;
        } else if !self.unity_console_errors.is_empty() && !content.is_empty() {
            // Ambiguous output counts an attempt, so stale errors cannot freeze the gate.
            self.unity_error_resolution_attempts += 1;
        }
        Ok(())
    }

    pub fn ingest_worker_result(&mut self, result: &WorkerRunResult) {
        for file in &result.touched_files {
            self.touched_files.add(file);
            if has_compilable_ext(file) {
                self.has_compilable_changes = true;
                // This run never saw the worker's compile.
                self.pending_files.add(file);
                self.last_build_ok = None;
            }
        }

        let issues = result
            .verification_results
            .iter()
            .any(|entry| entry.status == VerificationStatus::Issues);
        let review_errors = result
            .review_findings
            .iter()
            .any(|finding| finding.severity == ReviewSeverity::Error);
        if issues || review_errors || result.status != WorkerRunStatus::Completed {
            for file in &result.touched_files {
                self.pending_files.add(file);
            }
            self.last_build_ok = Some(false);
            return;
        }
        if !result.touched_files.is_empty() {
            self.last_verification_at = Some(sb_rt::date_now());
        }
    }

    /// Read-only state snapshot.
    pub fn get_state(&self) -> VerificationState {
        VerificationState {
            pending_files: self.pending_files.order.clone(),
            touched_files: self.touched_files.order.clone(),
            has_compilable_changes: self.has_compilable_changes,
            last_build_ok: self.last_build_ok,
            last_verification_at: self.last_verification_at,
            unity_console_errors: self.unity_console_errors.clone(),
            unity_error_resolution_attempts: self.unity_error_resolution_attempts,
            build_gate_exhausted: self.build_gate_exhausted(),
        }
    }
}
