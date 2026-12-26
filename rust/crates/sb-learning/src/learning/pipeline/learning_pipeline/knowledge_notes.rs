//! The bridge to the dev-knowledge vault: high-confidence instincts and clean-success verdicts
//! as notes a person can read. Without a writer every call does nothing.

use std::rc::Rc;

use sb_contracts::learning::types::{Instinct, Trajectory};
use sb_contracts::vault::vault_interface::DevKnowledgeNoteWriter;
use sb_js::JsString;
use sb_js::date::to_iso_string;
use sb_js::number::{number_to_string, to_fixed};
use sb_rt::start;
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::facade::{LearningPipeline, Result};
use super::repair::replace;
use crate::host::date_now;

/// Most vault-note ids remembered for dedup.
const MAX_NOTED_IDS: usize = 5_000;

/// `text.replace(/["\n]/g, " ")`.
fn unquoted(text: &[u16]) -> JsString {
    JsString::from_units(replace(text, r#"["\n]"#, "g", " "))
}

fn score_text(n: f64) -> String {
    to_fixed(n, 2).unwrap_or_default()
}

/// The lines of a note joined by `\n`.
fn joined(lines: &[&[u16]]) -> JsString {
    JsString::from_units(lines.join(&u16::from(b'\n')))
}

fn now_iso() -> String {
    to_iso_string(date_now()).unwrap_or_default()
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

impl LearningPipeline {
    /// Sets or takes away the writer of the dev-knowledge vault.
    pub fn set_note_writer(&self, writer: Option<Rc<dyn DevKnowledgeNoteWriter>>) {
        self.inner.note_writer.replace(writer);
    }

    /// Fire-and-forget, once for each id.
    fn write_knowledge_note(&self, dedup_id: String, rel_path: String, content: JsString) {
        let Some(writer) = self.inner.note_writer.borrow().clone() else {
            return;
        };
        {
            let mut noted = self.inner.noted_ids.borrow_mut();
            if noted.contains(&dedup_id) {
                return;
            }
            noted.insert(dedup_id);
            // Bounded, so a long-running daemon keeps no entry per trajectory for ever.
            if noted.len() > MAX_NOTED_IDS {
                noted.pop_front();
            }
        }
        drop(start(async move {
            writer.write_note(&rel_path, &content).await;
        }));
    }

    /// A newly created high-confidence instinct as a learned-heuristic note.
    pub(super) fn note_high_confidence_instinct(&self, instinct: &Instinct) -> Result<()> {
        if self.inner.note_writer.borrow().is_none()
            || instinct.confidence < self.inner.bayesian.active_threshold
        {
            return Ok(());
        }
        let trigger = sanitize_prompt_injection(instinct.trigger_pattern.slice(0, Some(500)))?;
        let action = sanitize_prompt_injection(instinct.action.slice(0, Some(500)))?;
        let title = unquoted(instinct.name.units());
        let id = instinct.id.as_str();
        let confidence = score_text(instinct.confidence);
        let mut title_line = units("title: \"");
        title_line.extend_from_slice(sb_js::trim_units(title.units()));
        title_line.push(u16::from(b'"'));
        let mut when = units("When: ");
        when.extend_from_slice(trigger.units());
        let mut then = units("Do: ");
        then.extend_from_slice(action.units());
        let content = joined(&[
            &units("---"),
            &title_line,
            &units(&format!("date: {}", now_iso())),
            &units(&format!("instinctId: {id}")),
            &units(&format!("confidence: {confidence}")),
            &units(&format!("type: {}", instinct.r#type.as_str())),
            &units("---"),
            &[],
            &units("## Learned Heuristic"),
            &when,
            &[],
            &then,
            &[],
            &units(&format!(
                "Confidence: {confidence} ({})",
                instinct.status.as_str()
            )),
            &[],
        ]);
        self.write_knowledge_note(
            format!("instinct:{id}"),
            format!("knowledge/instincts/{id}.md"),
            content,
        );
        Ok(())
    }

    /// A clean-success trajectory verdict as a note.
    pub(super) fn note_clean_success_verdict(
        &self,
        trajectory: &Trajectory,
        score: f64,
    ) -> Result<()> {
        if self.inner.note_writer.borrow().is_none() {
            return Ok(());
        }
        let description =
            sanitize_prompt_injection(trajectory.task_description.slice(0, Some(500)))?;
        let id = trajectory.id.as_str();
        let short = unquoted(description.units()).slice(0, Some(80));
        let short = sb_js::trim_units(short.units());
        let mut title_line = units("title: \"");
        if short.is_empty() {
            title_line.extend(units("Clean success"));
        } else {
            title_line.extend_from_slice(short);
        }
        title_line.push(u16::from(b'"'));
        let shown = if description.is_empty() {
            units("(no description)")
        } else {
            description.units().to_vec()
        };
        let score = score_text(score);
        let content = joined(&[
            &units("---"),
            &title_line,
            &units(&format!("date: {}", now_iso())),
            &units(&format!("trajectoryId: {id}")),
            &units(&format!("score: {score}")),
            &units("---"),
            &[],
            &units("## Verified Clean Success"),
            &shown,
            &[],
            &units(&format!(
                "Steps: {}; score={score}",
                number_to_string(trajectory.outcome.total_steps)
            )),
            &[],
            &units("## Key Learning"),
            &units("Approach that worked — verified clean success (no errors, no retries)."),
            &[],
        ]);
        self.write_knowledge_note(
            format!("verdict:{id}"),
            format!("knowledge/verdicts/{id}.md"),
            content,
        );
        Ok(())
    }
}

/// The one case of `pipeline/dev-knowledge-bridge.test.ts` that calls a private method; the
/// others are in `tests/ported_pipeline_evidence_test.rs`.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::cell::Cell;

    use sb_contracts::LocalFuture;
    use sb_contracts::learning::types::{DEFAULT_LEARNING_CONFIG, InstinctStatus};
    use sb_replay::TempDir;
    use sb_sqlite::Db;

    use super::*;
    use crate::learning::pipeline::learning_pipeline::NewInstinct;
    use crate::learning::storage::learning_storage::LearningStorage;

    #[derive(Default)]
    struct Written(Cell<usize>);

    impl DevKnowledgeNoteWriter for Written {
        fn write_note<'a>(&'a self, _: &'a str, _: &'a JsString) -> LocalFuture<'a, bool> {
            self.0.set(self.0.get() + 1);
            Box::pin(std::future::ready(true))
        }
    }

    #[test]
    fn dedups_creating_then_re_noting_the_same_instinct_id_writes_only_once() {
        let dir = TempDir::new().unwrap();
        let path = dir.join("learning.db");
        let home = dir.join("home");
        sb_rt::run(async move {
            let storage = LearningStorage::with_strada_home(Db::spawn().unwrap(), path, home);
            storage.initialize().unwrap();
            let config = DEFAULT_LEARNING_CONFIG.clone();
            let pipeline =
                LearningPipeline::new(storage.clone(), config, None, None, None).unwrap();
            let written = Rc::new(Written::default());
            pipeline.set_note_writer(Some(written.clone()));
            let instinct = pipeline
                .create_instinct(NewInstinct {
                    name: "teaching:dedup".into(),
                    r#type: "user_teaching".into(),
                    status: InstinctStatus::Active,
                    confidence: 0.9,
                    trigger_pattern: "trigger".into(),
                    action: "action".into(),
                    context_conditions: Vec::new(),
                    scope_type: None,
                    user_id: None,
                })
                .unwrap();
            pipeline.note_high_confidence_instinct(&instinct).unwrap();
            sb_rt::sleep(20.0).await;
            assert_eq!(written.0.get(), 1);
            pipeline.stop();
            storage.close().unwrap();
        })
        .unwrap();
    }
}
