//! What the run's tool registry and project tree say about verification.

use sb_contracts::agents::agent_state::StepResult;
use sb_js::JsString;

use crate::agents::autonomy::constants::{
    MUTATION_TOOLS, PROGRESS_MUTATION_TOOLS, runs_verification_check,
};
use crate::agents::autonomy::node_tool_offer::{is_node_scoped_task, select_node_tools};
use crate::agents::autonomy::strada_conformance::conformance_project_path;
use crate::agents::autonomy::verifier_pipeline_project_checks::{
    ProjectCheckRecord, measure_project_checks,
};
use crate::text::resolve;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolsRootSource {
    Lease,
    ProjectRoot,
}

impl ToolsRootSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lease => "the run's workspace lease",
            Self::ProjectRoot => "the project root (the run has no lease)",
        }
    }
}

/// Where the run's tools resolve paths: the run's workspace lease, else the project root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolsRoot {
    pub path: String,
    pub source: ToolsRootSource,
}

/// What an intervention's deps carry about it.
pub trait ToolsRootDeps {
    fn project_path(&self) -> Option<&str>;
    fn set_tools_root(&mut self, root: ToolsRoot);
}

/// The run loop's deps, told where its tools write: the lease, else the project root.
pub fn with_tools_root<T: ToolsRootDeps>(deps: Option<T>, lease_path: Option<&str>) -> Option<T> {
    let mut deps = deps?;
    let source = if lease_path.is_some() {
        ToolsRootSource::Lease
    } else {
        ToolsRootSource::ProjectRoot
    };
    if let Some(path) = conformance_project_path(lease_path, deps.project_path()).map(str::to_owned)
    {
        deps.set_tools_root(ToolsRoot { path, source });
    }
    Some(deps)
}

/// When the tools write in a lease, the project root it was copied from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRootScan {
    /// As passed in.
    pub project_root: Option<String>,
    /// `None`: not passed in, or not readable.
    pub checks: Option<ProjectCheckRecord>,
}

/// What the run's tool registry says about verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerificationToolingRecord {
    /// How many tools the run was offered.
    pub offered: usize,
    /// Those that run a check: a build, tests, the game.
    pub check_tools: Vec<String>,
    /// What the project tree holds for `shell_exec` to check; `None` when it is not offered.
    pub project_checks: Option<ProjectCheckRecord>,
    /// Which tree `project_checks.root` is; `None` is a root not known to be where the tools
    /// write.
    pub tree_read: Option<ToolsRootSource>,
    /// Writers that succeeded in this run naming no path.
    pub pathless_writers: Vec<String>,
    /// Absent without a lease.
    pub copied_from: Option<ProjectRootScan>,
}

/// The one source a record can have.
pub const TOOLING_SOURCE: &str = "tool registry offered to this turn";
pub const ROOT_NOT_PASSED: &str =
    "the orchestrator's project root; where the tools write was not passed in";

impl VerificationToolingRecord {
    pub fn tree_read_text(&self) -> &'static str {
        self.tree_read
            .map_or(ROOT_NOT_PASSED, ToolsRootSource::as_str)
    }
}

/// Why this turn's offer is no measure of what the registry holds, or `None` when it is one.
pub fn offer_unknown_because(
    tool_names: Option<&[String]>,
    task_description: &str,
) -> Option<&'static str> {
    let Some(names) = tool_names.filter(|n| !n.is_empty()) else {
        return Some("no tool list was passed in");
    };
    if names
        .iter()
        .all(|name| PROGRESS_MUTATION_TOOLS.contains(&name.as_str()))
    {
        return Some("only the writers were offered this turn (restrictToProgressTools)");
    }
    if is_node_scoped_task(task_description)
        && select_node_tools(task_description, names, |name| name.as_str()).narrowed
    {
        return Some("the plan node's offer was narrowed to the tools it names (selectNodeTools)");
    }
    None
}

/// Writers whose target is a path they leave behind; a deletion leaves nothing.
fn leaves_a_file(tool: &str) -> bool {
    MUTATION_TOOLS.contains(&tool) && tool != "file_delete" && tool != "file_delete_directory"
}

/// `None` when the offer or, with `shell_exec` offered, the tree cannot be read: the ordinary
/// gates apply. `root` is the tree to read.
pub fn measure_verification_tooling(
    tool_names: Option<&[String]>,
    task_description: &str,
    root: Option<&str>,
    steps: &[StepResult],
    tools_root: Option<&ToolsRoot>,
    project_root: Option<&str>,
) -> Option<VerificationToolingRecord> {
    let names = tool_names?;
    if offer_unknown_because(tool_names, task_description).is_some() {
        return None;
    }
    let mut project_checks = None;
    let mut copied_from = None;
    if names.iter().any(|n| n == "shell_exec") {
        let writes: Vec<String> = steps
            .iter()
            .filter(|s| s.success && leaves_a_file(&s.tool_name))
            .filter_map(|s| s.target_path.as_ref().map(JsString::to_string_lossy))
            .collect();
        let root = root.filter(|r| !r.is_empty())?;
        let checks = measure_project_checks(root, None, None, &writes)?;
        let leased = tools_root.is_some_and(|r| r.source == ToolsRootSource::Lease);
        if leased && project_root.is_none_or(|p| resolve(&[p]) != resolve(&[&checks.root])) {
            copied_from = Some(ProjectRootScan {
                project_root: project_root.map(str::to_owned),
                checks: project_root
                    .filter(|p| !p.is_empty())
                    .and_then(|p| measure_project_checks(p, None, None, &[])),
            });
        }
        project_checks = Some(checks);
    }
    let mut pathless_writers: Vec<String> = Vec::new();
    for step in steps {
        if step.success
            && step.target_path.is_none()
            && MUTATION_TOOLS.contains(&step.tool_name.as_str())
            && !pathless_writers.contains(&step.tool_name)
        {
            pathless_writers.push(step.tool_name.clone());
        }
    }
    Some(VerificationToolingRecord {
        offered: names.len(),
        check_tools: names
            .iter()
            .filter(|n| runs_verification_check(n))
            .cloned()
            .collect(),
        project_checks,
        tree_read: tools_root.map(|r| r.source),
        pathless_writers,
        copied_from,
    })
}
