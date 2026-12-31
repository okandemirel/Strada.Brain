//! `agents/autonomy/completion-review-answers.ts`: which later success answers a failed step, as
//! recorded and measured.

use std::io::ErrorKind;

use sb_contracts::agents::agent_state::StepResult;
use sb_js::{JsError, JsString, path};
use sb_rt::common::path_containment::{NATIVE, is_at_or_inside, is_strictly_inside};
use sb_security::vault::path_policy::canonical_vault_path;

use super::constants::MUTATION_TOOLS;
use super::review_text::trim;
use crate::text::{relative, resolve};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerKind {
    /// The same call, tool and input, succeeded later.
    Rerun,
    /// The same file-creating writer later wrote the path that failed.
    SamePath,
    /// The path that failed cannot exist, and the same writer later wrote a file of that name in
    /// another directory.
    SameName,
}

impl AnswerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AnswerKind::Rerun => "rerun",
            AnswerKind::SamePath => "same-path",
            AnswerKind::SameName => "same-name",
        }
    }
}

/// A failed step and the later success that answered it.
#[derive(Clone, Debug, PartialEq)]
pub struct FailureAnswer {
    pub tool: String,
    /// The first line of what the failed step reported.
    pub error: JsString,
    pub kind: AnswerKind,
    pub failed_target: Option<JsString>,
    pub answer_target: Option<JsString>,
    /// The failed path's directory that was measured to be a file, relative to the project root.
    pub blocked_by: Option<String>,
}

/// Writers that create the file they name.
const FILE_CREATING_WRITERS: &[&str] = &["file_write", "file_create"];

/// The run a failure belongs to: every step it recorded, and the task it was given.
pub struct FailureRun<'a> {
    pub steps: &'a [StepResult],
    pub task: &'a str,
}

/// Which later success answers `step`, if any.
pub fn failure_answered_by(
    step: &StepResult,
    later: &[StepResult],
    project_root: Option<&str>,
    run: &FailureRun<'_>,
) -> Result<Option<FailureAnswer>, JsError> {
    let first_line = step
        .summary
        .units()
        .split(|&u| u == u16::from(b'\n'))
        .next();
    let answer = |kind, answer_target, blocked_by| {
        Some(FailureAnswer {
            tool: step.tool_name.clone(),
            error: trim(&JsString::from_units(
                first_line.unwrap_or_default().to_vec(),
            )),
            kind,
            failed_target: step.target_path.clone(),
            answer_target,
            blocked_by,
        })
    };
    let same_tool: Vec<&StepResult> = later
        .iter()
        .filter(|next| next.success && next.tool_name == step.tool_name)
        .collect();
    if step.input_signature.is_some()
        && same_tool
            .iter()
            .any(|next| next.input_signature == step.input_signature)
    {
        return Ok(answer(AnswerKind::Rerun, None, None));
    }
    let Some(target) = &step.target_path else {
        return Ok(None);
    };
    if !FILE_CREATING_WRITERS.contains(&step.tool_name.as_str()) {
        return Ok(None);
    }
    let failed = path_spelling(&distinct(target));
    let spelled = |next: &StepResult| {
        next.target_path
            .as_ref()
            .map(|p| path_spelling(&distinct(p)))
    };
    if let Some(same_path) = same_tool
        .iter()
        .find(|next| spelled(next).is_some_and(|p| p == failed))
    {
        return Ok(answer(
            AnswerKind::SamePath,
            same_path.target_path.clone(),
            None,
        ));
    }
    let name = path::posix::basename(&failed);
    let Some(same_name) = same_tool
        .iter()
        .find(|next| spelled(next).is_some_and(|p| path::posix::basename(&p) == name))
    else {
        return Ok(None);
    };
    let Some(blocked_by) = file_on_path(project_root, &target.to_string_lossy()) else {
        return Ok(None);
    };
    let root = project_root.unwrap_or_default();
    if made_by_the_run(&blocked_by, run.steps, root)
        || task_names_another_unwritten(name, run, root)?
    {
        return Ok(None);
    }
    Ok(answer(
        AnswerKind::SameName,
        same_name.target_path.clone(),
        Some(blocked_by),
    ))
}

/// The same file under `root`, however each side was spelled: as typed, or as the filesystem
/// spells it.
fn same_place(root: &str, a: &str, b: &str) -> bool {
    let first = resolve(&[root, &path_spelling(a)]);
    let second = resolve(&[root, &path_spelling(b)]);
    first == second || canonical_vault_path(&first) == canonical_vault_path(&second)
}

/// Inside `root` in neither of its spellings, typed or real.
fn outside_both_spellings(root: &str, path: &str) -> bool {
    let typed = resolve(&[root, &path_spelling(path)]);
    !is_at_or_inside(&resolve(&[root]), &typed, &NATIVE)
        && !is_at_or_inside(
            &canonical_vault_path(root),
            &canonical_vault_path(&typed),
            &NATIVE,
        )
}

/// The run may have made `blocker`.
fn made_by_the_run(blocker: &str, steps: &[StepResult], root: &str) -> bool {
    steps.iter().any(|s| {
        if !s.success {
            return false;
        }
        let writer = MUTATION_TOOLS.contains(&s.tool_name.as_str());
        match &s.target_path {
            None => writer,
            Some(target) => {
                let target = target.to_string_lossy();
                same_place(root, &target, blocker)
                    || (writer && outside_both_spellings(root, &target))
            }
        }
    })
}

/// The task names a path with this file name that no successful step wrote.
fn task_names_another_unwritten(
    name: &str,
    run: &FailureRun<'_>,
    root: &str,
) -> Result<bool, JsError> {
    let written: Vec<String> = run
        .steps
        .iter()
        .filter(|s| s.success)
        .filter_map(|s| s.target_path.as_ref().map(JsString::to_string_lossy))
        .collect();
    let named = re!(
        r"(?<![\w./-])((?:[\w.-]+\/)*[\w-][\w.-]*\.[A-Za-z0-9]+)(?![\w/-])",
        "gu"
    )
    .all(run.task)?;
    Ok(named
        .iter()
        .filter_map(|m| crate::re::group(m, 1))
        .filter(|p| path::posix::basename(&path_spelling(p)) == name)
        .any(|p| !written.iter().any(|w| same_place(root, w, &p))))
}

/// `path` as text that compares as its units do: a lone surrogate, which `String` cannot hold,
/// becomes a private-use character of its own rather than the one U+FFFD they would all share.
/// Only for paths that are compared; the disk is asked with the lossy text, as Node asks it.
fn distinct(path: &JsString) -> String {
    char::decode_utf16(path.units().iter().copied())
        .map(|unit| {
            unit.unwrap_or_else(|lone| {
                let own = 0xF_0000 + u32::from(lone.unpaired_surrogate() - 0xD800);
                char::from_u32(own).unwrap_or(char::REPLACEMENT_CHARACTER)
            })
        })
        .collect()
}

/// One spelling for a path a tool was given: forward slashes, no "./", no "a/../".
fn path_spelling(of: &str) -> String {
    path::posix::normalize(&sb_js::trim(of).replace('\\', "/"))
}

/// The directory of `target` that is a file, measured now under `project_root`, relative to it.
/// `None` when every directory of it that exists is a directory, and whenever it cannot be
/// measured.
pub fn file_on_path(project_root: Option<&str>, target: &str) -> Option<String> {
    let root = resolve(&[project_root.filter(|r| !r.is_empty())?]);
    // Only directories strictly inside the root are measured: a target outside it has none.
    let mut dir = path::dirname(&resolve(&[&root, target]));
    while is_strictly_inside(&root, &dir, &NATIVE) {
        match std::fs::metadata(&dir) {
            Ok(found) => {
                return (!found.is_dir()).then(|| relative(&root, &dir));
            }
            Err(error)
                if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                return None;
            }
            Err(_) => dir = path::dirname(&dir),
        }
    }
    None
}
