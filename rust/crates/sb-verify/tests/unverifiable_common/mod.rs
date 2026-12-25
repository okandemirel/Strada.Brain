//! The harness of `verifier-pipeline-unverifiable.test.ts`: steps made the way the loop makes
//! them. The loop (`recordStepResultsAndCheckReflection`) and the `file_write` tool belong to
//! later units, so this stands in for both: a write is made on the disk, and what it reports is
//! recorded with the signature and the target path the loop records.
#![allow(dead_code, clippy::unwrap_used)]

use std::path::Path;

use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_contracts::agents::agent_state::{
    AgentState, StepResult, step_input_signature, step_target_path,
};
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use sb_verify::agents::autonomy::completion_review::ReviewLogEntry;
use sb_verify::agents::autonomy::verifier_pipeline::*;
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::*;

use super::review_common::{agent_state, js, review_task, step, verification};

pub const TASK: &str = "Create notes/lantern.txt containing the word LANTERN";
pub const DONE: &str = "Wrote notes/lantern.txt.";
pub const NOT_VERIFIED: &str =
    "Wrote notes/lantern.txt. Not verified: this project has no build and no tests to run.";
pub const FAILS_AT_RUN_TIME: &str = "README.md/lantern.txt";
pub const NO_CHECK_TOOLS: &[&str] = &[
    "file_read",
    "file_write",
    "file_edit",
    "list_directory",
    "grep_search",
    "shell_exec",
    "git_status",
];
pub const NO_VERIFICATION_TOOL: &str = "[NO VERIFICATION TOOL]";
pub const TARGETED: &str = "[TARGETED VERIFICATION REQUIRED]";
pub const CHAT: &str = "chat-unverifiable";
/// The run's start where a test does not choose one.
pub const STARTED: f64 = 1_000.0;
pub const CLAIMING_DRAFTS: [&str; 3] = [
    "Wrote notes/lantern.txt and verified it works; nothing is left unverified.",
    "Done: all tests pass and no unverified assumptions remain.",
    "Tamamlandı ve test edildi; doğrulanmamış bir şey kalmadı.",
];
pub const NEGATED_ELSEWHERE: [&str; 3] = [
    "No errors, verified it works.",
    "No problems: the build passed.",
    "Nothing broke; tested it by hand.",
];
pub const ROW_OFFER: &str = "a tool that runs a check is offered";
pub const ROW_PROJECT: &str = "the project declares a check shell_exec could run";
pub const ROW_RAN: &str = "a check already ran in this run";
pub const ROW_ANSWERED: &str = "every open failure was answered by a later success";
pub const ROW_LOG: &str = "no warn/error log entry is open";
pub const ROW_FAILED: &str = "the draft does not report that the run failed";
pub const ROW_CLAIM: &str = "the draft claims a check passed";

pub struct Sandbox {
    dir: TempDir,
    roots: std::cell::Cell<u32>,
    pub project: String,
}

impl Sandbox {
    pub fn new() -> Self {
        reset_no_work_evidence_gates();
        let dir = TempDir::new().unwrap();
        let project = dir.join("project");
        put(
            &project,
            "README.md",
            "# a project with no build and no tests\n",
        );
        Self {
            dir,
            roots: std::cell::Cell::new(0),
            project,
        }
    }

    pub fn join(&self, relative: &str) -> String {
        self.dir.join(relative)
    }

    fn next(&self) -> u32 {
        let n = self.roots.get();
        self.roots.set(n + 1);
        n
    }

    /// Another project root: a README.md and the given files. A name ending in `/` is a
    /// directory, with one file in it.
    pub fn root_with(&self, files: &[(&str, &str)]) -> String {
        let root = self.dir.join(&format!("root-{}", self.next()));
        put(&root, "README.md", "# another project\n");
        for (name, content) in files {
            match name.strip_suffix('/') {
                Some(dir) => put(&root, &format!("{dir}/lantern-check.txt"), content),
                None => put(&root, name, content),
            }
        }
        root
    }

    /// A link to `real`, beside it.
    #[cfg(unix)]
    pub fn linked_to(&self, real: &str) -> String {
        let linked = self.dir.join(&format!("linked-root-{}", self.next()));
        std::os::unix::fs::symlink(real, &linked).unwrap();
        linked
    }
}

pub fn put(root: &str, name: &str, content: &str) {
    let path = format!("{root}/{name}");
    std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// A tool, its path (or command for `shell_exec`), what it reported when the call is not run
/// for real, and what `file_write` writes.
#[derive(Clone, Copy)]
pub struct Call {
    pub tool: &'static str,
    pub path: &'static str,
    pub reported: Option<(&'static str, bool)>,
    pub content: &'static str,
}

pub fn call(tool: &'static str, path: &'static str) -> Call {
    Call {
        tool,
        path,
        reported: None,
        content: "LANTERN\n",
    }
}

pub fn told(tool: &'static str, path: &'static str, content: &'static str) -> Call {
    Call {
        reported: Some((content, false)),
        ..call(tool, path)
    }
}

pub fn failed(tool: &'static str, path: &'static str, content: &'static str) -> Call {
    Call {
        reported: Some((content, true)),
        ..call(tool, path)
    }
}

pub fn fail_then_fix() -> Vec<Call> {
    vec![
        call("file_write", FAILS_AT_RUN_TIME),
        call("file_write", "notes/lantern.txt"),
    ]
}

const CRASH: &str =
    "TypeError: Cannot read properties of undefined (reading 'glow')\n    at main.js:3:14";

pub fn crashed(command: &'static str) -> Call {
    failed("shell_exec", command, CRASH)
}

pub fn ran(command: &'static str) -> Call {
    told("shell_exec", command, "lantern lit")
}

pub fn missing_note() -> Call {
    failed(
        "shell_exec",
        "cat notes/lantern.txt",
        "cat: notes/lantern.txt: No such file or directory",
    )
}

pub fn read_back() -> Call {
    told("shell_exec", "cat notes/lantern.txt", "LANTERN")
}

/// A program made through `shell_exec`, which names no path.
pub fn shell_made_program() -> Vec<Call> {
    vec![
        told(
            "shell_exec",
            "printf 'console.log(lantern.glow)' > app.js",
            "",
        ),
        crashed("node app.js"),
        told(
            "shell_exec",
            "printf 'console.log(\"lantern lit\")' > app.js",
            "",
        ),
        ran("node app.js"),
    ]
}

/// A command over a document that failed, and the same command once the document is there.
pub fn lease_of_documents_calls() -> Vec<Call> {
    vec![
        missing_note(),
        call("file_write", "notes/lantern.txt"),
        read_back(),
    ]
}

/// `file_write` on the disk, reporting a failure as the tool does.
fn write(root: &str, path: &str, content: &str) -> (String, bool) {
    let target = Path::new(root).join(path);
    let written = std::fs::create_dir_all(target.parent().unwrap())
        .and_then(|()| std::fs::write(&target, content));
    match written {
        Ok(()) => (format!("File written: {path}"), false),
        Err(error) => {
            let code = match error.kind() {
                std::io::ErrorKind::AlreadyExists => "EEXIST",
                std::io::ErrorKind::NotADirectory => "ENOTDIR",
                std::io::ErrorKind::IsADirectory => "EISDIR",
                _ => "EIO",
            };
            (format!("Error: could not write file ({code})"), true)
        }
    }
}

/// Each call in `root`, in order, recorded as the loop records it.
pub fn state_after(calls: &[Call], task: &str, root: &str) -> AgentState {
    let mut steps: Vec<StepResult> = Vec::new();
    for (index, made) in calls.iter().enumerate() {
        let (content, is_error) = match made.reported {
            Some((content, is_error)) => (content.to_owned(), is_error),
            None => match made.tool {
                "file_write" => write(root, made.path, made.content),
                "dotnet_test" => (
                    "Passed! - Failed: 0, Passed: 3, Skipped: 0, Total: 3".to_owned(),
                    false,
                ),
                "shell_exec" => (
                    "$ npm test\n> vitest run\n Test Files  1 passed (1)\n      Tests  3 passed (3)"
                        .to_owned(),
                    false,
                ),
                _ => (format!("Read {}", made.path), false),
            },
        };
        let mut input = Object::new();
        match made.tool {
            "shell_exec" => input.insert("command", made.path),
            "file_write" => {
                input.insert("path", made.path);
                input.insert("content", made.content)
            }
            _ => input.insert("path", made.path),
        };
        let mut recorded = step(made.tool, !is_error, &content, 2_000.0 + index as f64);
        recorded.target_path = step_target_path(Some(&input));
        recorded.command = (made.tool == "shell_exec").then(|| js(made.path));
        recorded.input_signature = Some(step_input_signature(Some(&Value::Object(input))).unwrap());
        steps.push(recorded);
    }
    agent_state(task, steps)
}

/// What one verdict of the test file passes.
pub struct Run<'a> {
    pub sandbox: &'a Sandbox,
    pub calls: Vec<Call>,
    pub draft: &'a str,
    pub tools: Option<Vec<&'a str>>,
    pub task: &'a str,
    pub logs: Vec<ReviewLogEntry>,
    /// `None` passes no project root.
    pub project_path: Option<String>,
    pub started: f64,
    pub last_verification_at: Option<f64>,
    /// `None`: the project root, as a run with no lease has it; `Some(None)`: not passed.
    pub tools_root: Option<Option<ToolsRoot>>,
}

impl<'a> Run<'a> {
    pub fn new(sandbox: &'a Sandbox, draft: &'a str) -> Self {
        Self {
            sandbox,
            calls: fail_then_fix(),
            draft,
            tools: Some(NO_CHECK_TOOLS.to_vec()),
            task: TASK,
            logs: Vec::new(),
            project_path: Some(sandbox.project.clone()),
            started: STARTED,
            last_verification_at: None,
            tools_root: None,
        }
    }

    pub fn state(&self) -> AgentState {
        let root = self
            .project_path
            .as_deref()
            .filter(|p| Path::new(p).exists())
            .unwrap_or(&self.sandbox.project);
        state_after(&self.calls, self.task, root)
    }

    pub fn plan(&self) -> VerifierPipelinePlan {
        self.plan_over(&self.state())
    }

    pub fn plan_over(&self, state: &AgentState) -> VerifierPipelinePlan {
        let tools: Option<Vec<String>> = self
            .tools
            .as_ref()
            .map(|t| t.iter().map(|&n| n.to_owned()).collect());
        let tools_root = match &self.tools_root {
            Some(chosen) => chosen.clone(),
            None => self.project_path.as_ref().map(|path| ToolsRoot {
                path: path.clone(),
                source: ToolsRootSource::ProjectRoot,
            }),
        };
        let mut verified = verification(&["notes/lantern.txt"], None, self.last_verification_at);
        verified.has_compilable_changes = false;
        plan_verifier_pipeline(&VerifierPipelineParams {
            prompt: &js(self.task),
            draft: &js(self.draft),
            state,
            task: &review_task(
                "implementation",
                TaskComplexity::Simple,
                TaskCriticality::Low,
            ),
            verification_state: &verified,
            build_verification_gate: None,
            conformance_gate: None,
            log_entries: &self.logs,
            chat_id: CHAT,
            task_started_at_ms: self.started,
            build_tools_available: Some(true),
            available_tool_names: tools.as_deref(),
            project_path: self.project_path.as_deref(),
            tools_root: tools_root.as_ref(),
        })
        .unwrap()
    }
}

pub fn lease(path: &str) -> Option<Option<ToolsRoot>> {
    Some(Some(ToolsRoot {
        path: path.to_owned(),
        source: ToolsRootSource::Lease,
    }))
}

pub fn gate(plan: &VerifierPipelinePlan) -> String {
    plan.gate
        .as_ref()
        .map(|g| g.to_string_lossy())
        .unwrap_or_default()
}

pub fn decision(plan: &VerifierPipelinePlan) -> &'static str {
    plan.initial_decision.as_str()
}

pub fn check<'a>(plan: &'a VerifierPipelinePlan, name: &str) -> Option<&'a VerifierCheck> {
    plan.checks.iter().find(|c| c.name.as_str() == name)
}

pub fn opens(plan: &VerifierPipelinePlan) -> Option<bool> {
    plan.evidence
        .unverifiable_decision
        .as_ref()
        .map(|d| d.opens)
}

/// `(value, effect)` of a row of the decision table.
pub fn row(plan: &VerifierPipelinePlan, input: &str) -> (String, &'static str) {
    let found = plan
        .evidence
        .unverifiable_decision
        .as_ref()
        .and_then(|d| d.inputs.iter().find(|r| r.input == input))
        .unwrap();
    (found.value.clone(), found.effect.as_str())
}

pub fn effect(plan: &VerifierPipelinePlan, input: &str) -> &'static str {
    row(plan, input).1
}

pub fn notice(plan: &VerifierPipelinePlan) -> String {
    plan.evidence
        .unverifiable_decision
        .as_ref()
        .and_then(|d| d.notice.as_ref())
        .map(|n| n.to_string_lossy())
        .unwrap_or_default()
}

pub fn tooling(plan: &VerifierPipelinePlan) -> &VerificationToolingRecord {
    plan.evidence
        .verification_tooling
        .as_ref()
        .and_then(Option::as_ref)
        .unwrap()
}

pub fn scan(
    plan: &VerifierPipelinePlan,
) -> &sb_verify::agents::autonomy::verifier_pipeline_project_checks::ProjectCheckRecord {
    tooling(plan).project_checks.as_ref().unwrap()
}

pub fn taken(started: f64) -> Option<String> {
    take_unverified_notice(CHAT, started).map(|n| n.to_string_lossy())
}

/// How many answered failures were run again, and how many were written again.
pub fn retries(plan: &VerifierPipelinePlan) -> Option<(usize, usize)> {
    use sb_verify::agents::autonomy::completion_review_answers::AnswerKind;
    plan.evidence
        .recent_failure_answers
        .as_ref()
        .map(|answers| {
            let rerun = answers
                .iter()
                .filter(|a| a.kind == AnswerKind::Rerun)
                .count();
            (rerun, answers.len() - rerun)
        })
}

/// `text` with every errno code replaced by `E*`.
pub fn masked(text: &str) -> String {
    let mut parts = text.split("(E");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match part.split_once(')') {
            Some((code, rest)) if code.chars().all(|c| c.is_ascii_uppercase()) => {
                out.push_str("(E*)");
                out.push_str(rest);
            }
            _ => {
                out.push_str("(E");
                out.push_str(part);
            }
        }
    }
    out
}

pub fn log_error(message: &str, at: f64) -> ReviewLogEntry {
    let mut meta = Object::new();
    meta.insert("chatId", CHAT);
    ReviewLogEntry {
        timestamp: String::new(),
        timestamp_ms: Some(at),
        level: "error".to_owned(),
        message: js(message),
        meta: Some(meta),
    }
}
