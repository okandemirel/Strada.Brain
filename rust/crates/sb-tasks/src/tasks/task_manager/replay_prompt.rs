//! The prompt a replayed task is given.

use sb_contracts::tasks::types::Task;
use sb_js::{JsString, js_join};

use super::lifecycle::{TaskManager, sanitize};
use crate::Error;
use crate::js::{head, test, trimmed};
use crate::tasks::auto_resume::strip_retry_machinery;
use crate::tasks::prior_progress::file_list;

/// The three replay prefaces `build_replay_prompt` writes; a prompt starting with one IS a replay.
const REPLAY_PREFACE_RE: &str = r"^(?:Previous background execution was interrupted\.|The previous plan was attempted and then attempted again|Previous background execution failed or stalled\.)";

pub fn is_replay_prompt(prompt: &JsString) -> bool {
    let units = prompt.units();
    let start = units
        .iter()
        .position(|&u| !char::from_u32(u32::from(u)).is_some_and(sb_js::is_js_space))
        .unwrap_or(units.len());
    test(REPLAY_PREFACE_RE, "", &units[start..])
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReplayMode {
    Retry,
    Resume,
    Replan,
}

const RESUME_PREFACE: &str = "Previous background execution was interrupted. Resume from the strongest checkpoint, preserve completed work, and only redo what is necessary.";
const REPLAN_PREFACE: &str = "The previous plan was attempted and then attempted again, and the second round finished nothing the first had not. Do not repeat it — and do NOT plan an audit: no step of the new plan may be 'audit/extract/review previous work' (measured: such plans deliver nothing). Produce a different DOING plan — a different decomposition, a different order, or smaller steps that sidestep whatever blocked the last one, every step an implementation or verification of the ORIGINAL task's requirements. Completed work still stands; keep it.";
const RETRY_PREFACE: &str = "Previous background execution failed or stalled. CONTINUE THE WORK — do not audit, reconstruct or re-verify previous attempts (measured: retries whose preface said 'analyze the failure' spent whole runs producing forensic audits and zero deliverables). One glance at the checkpoint below to see what already exists, then pick the first unmet requirement of the ORIGINAL task and implement it.";

/// A retry countdown is machinery noise, not a checkpoint.
const COUNTDOWN_RE: &str = r"Auto-retry \d+\/\d+ in ~\d+s";

impl TaskManager {
    pub(super) fn build_replay_prompt(
        &self,
        task: &Task,
        mode: ReplayMode,
    ) -> Result<JsString, Error> {
        let preface = match mode {
            ReplayMode::Resume => RESUME_PREFACE,
            ReplayMode::Replan => REPLAN_PREFACE,
            ReplayMode::Retry => RETRY_PREFACE,
        };
        // The NEAREST non-replay ancestor's prompt: `task.prompt` of a retried task is itself a
        // replay prompt, and quoting it would nest a preface per generation.
        let mut request = JsString::from("Original request: ");
        request.push(&self.original_prompt_for(task));
        let mut lines: Vec<JsString> = vec![preface.into(), JsString::new(), request];

        if let Some(result) = task.result.as_ref().map(trimmed)
            && !result.is_empty()
            && !test(COUNTDOWN_RE, "", result.units())
        {
            let mut line = JsString::from("Last known checkpoint:\n");
            line.push(&head(&strip_retry_machinery(&result), 1200));
            lines.extend([JsString::new(), line]);
        }
        if let Some(error) = task.error.as_ref().filter(|e| !e.is_empty()) {
            let failure = strip_retry_machinery(&sanitize(error)?);
            if !failure.is_empty() {
                let mut line = JsString::from("Last known failure:\n");
                line.push(&head(&failure, 800));
                lines.extend([JsString::new(), line]);
            }
        }

        // The rolling checkpoint knows which files the previous run actually touched. Its read
        // is best-effort.
        if let Ok(files) = self.touched_files(&task.id, 40)
            && !files.is_empty()
        {
            let mut line = JsString::from(
                "Files the previous run already created/modified (verify before redoing):\n",
            );
            line.push(&file_list(&files));
            lines.extend([JsString::new(), line]);
        }

        Ok(js_join(&lines, "\n"))
    }
}
