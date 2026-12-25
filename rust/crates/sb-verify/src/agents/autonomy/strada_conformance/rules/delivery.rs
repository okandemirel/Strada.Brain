//! What the run claims to have delivered, against what was measured.

use std::rc::Rc;

use sb_js::JsError;

use crate::agents::autonomy::spec_scope::{assess_spec_scope_of_text, find_design_doc};
use crate::text::{exists, join, read_utf8};

use super::super::{Error, StradaConformanceGuard};

impl StradaConformanceGuard {
    /// Test seam for the original's reach into the private rule: the spec-scope ask as it
    /// stands once this run has written project code.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn spec_scope_prompt_after_a_write(&self) -> Option<String> {
        self.state.borrow_mut().wrote_project_code = true;
        self.spec_scope_prompt()
    }

    /// The gate that names the scheduled elements no code implements.
    pub(crate) fn spec_scope_prompt(&self) -> Option<String> {
        // Keyed on whether game code was written at all, not on the Modules/ convention.
        if !self.state.borrow().wrote_project_code {
            return None;
        }
        let project = self.project_path()?;
        if !exists(&join(&[project, "Assets"])) {
            return None;
        }
        self.spec_scope_text(project).ok().flatten()
    }

    fn spec_scope_text(&self, project: &str) -> Result<Option<String>, JsError> {
        let Some(text) = self.design_doc_text(project) else {
            return Ok(None);
        };
        let report = assess_spec_scope_of_text(project, &text, None, None, None)?;
        // A partial code corpus cannot prove an element absent.
        if report.scheduled == 0 || report.missing.is_empty() || report.corpus_partial {
            return Ok(None);
        }
        let names = report
            .missing
            .iter()
            .take(8)
            .map(|m| format!("{} ({})", m.name, m.unlock))
            .collect::<Vec<_>>()
            .join(", ");
        let rest = match report.missing.len() {
            n if n > 8 => format!(" — and {} more", n - 8),
            _ => String::new(),
        };
        // The ask uses only the document's own terms, and says where they are.
        let specified_by = match &self.options.design_doc {
            None => "Implement each as the design document specifies it".to_owned(),
            Some(doc) => match &doc.path {
                Some(path) => format!("Implement each as {path} specifies it"),
                None => {
                    "This campaign's GDD is not saved in the project, so no file holds it — do \
                         not look for one: a design document in the repo is another document. \
                         Implement each as your task states the GDD specifies it"
                        .to_owned()
                }
            },
        };
        Ok(Some(format!(
            "[STRADA SPEC SCOPE] The design document schedules {} elements; {} have no \
             implementation in this project: {names}{rest}. The spec is the contract — a delivery \
             that omits scheduled elements is partial, not done. {specified_by} — its rules and its \
             interactions with the other elements — following the project's module pattern, and \
             make it reachable in the shipped game.",
            report.scheduled,
            report.missing.len()
        )))
    }

    /// The text the schedule rules judge against: a campaign's own GDD, never a discovered one.
    /// A failed search or read is no text, as both callers catch it.
    pub(crate) fn design_doc_text(&self, project: &str) -> Option<String> {
        if let Some(campaign) = &self.options.design_doc {
            return campaign.text.clone();
        }
        let path = find_design_doc(project).ok()?.filter(|p| !p.is_empty())?;
        read_utf8(&path).ok()
    }

    /// Conditions that must hold before this work counts as delivered, and do not. A gate's ask
    /// budget governs how often the agent is asked; this governs what may be claimed.
    pub fn unmet_delivery_conditions(&self) -> Result<Vec<String>, Error> {
        if !self.is_enabled() {
            return Ok(Vec::new());
        }
        // Every condition is about this run's own artifacts, not the schedule.
        let mut unmet = Vec::new();
        let not_drawn = self.cached(
            |c| &c.nothing_drawn,
            || Ok(self.nothing_drawn_reason()?.map(Rc::from)),
        )?;
        if let Some(reason) = not_drawn {
            unmet.push(format!(
                "the game has never been observed to render: {reason}"
            ));
        }

        let wiring = self.cached(|c| &c.wiring, || self.assess_wiring())?;
        if let Some(wiring) = wiring.as_ref().filter(|w| !w.wired) {
            let problems = wiring
                .problems
                .iter()
                .map(|p| p.detail.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            unmet.push(format!(
                "this run wrote game code and the project is not a runnable game: {problems}"
            ));
        }
        let never_started = {
            let state = self.state.borrow();
            state.wrote_project_code && !state.attempted_playmode_verification
        };
        if never_started && wiring.is_some_and(|w| w.wired) {
            unmet.push(
                "the scene is assembled and wired but this run never started the game \
                 (unity_playmode_verify was never called), so nothing has been shown to run"
                    .to_owned(),
            );
        }

        let views = self.cached(|c| &c.views, || self.assess_views())?;
        if let Some(views) = views.filter(|v| !v.camersless_scenes.is_empty()) {
            unmet.push(format!(
                "{} holds no Camera, so nothing in it is drawn",
                views.camersless_scenes.join(", ")
            ));
        }
        Ok(unmet)
    }
}
