//! `report`: how to run the delivered project, and what of the campaign goes into the durable
//! project history.

use sb_acceptance::campaign::how_to_run::{
    HowToRunFacts, extract_core_loop, read_file_utf8, read_unity_version, render_how_to_run,
    test_platform_from_verdict,
};
use sb_acceptance::campaign::model::{Campaign, CampaignState, MilestoneStatus};
use sb_acceptance::campaign::scene_hygiene::{DefaultSceneHygieneIo, assess_scene_hygiene};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::path::join;
use sb_records::history::project_history::ProjectHistoryVersion;
use sb_records::history::project_history_recorder::{
    ProjectHistoryRecorder, ProjectHistoryRecorderInput, ProjectHistoryRecorderOwner,
    safe_record_project_history,
};

use super::super::manager::CampaignSpendReader;
use super::super::{CampaignCell, CampaignManager};
use super::cat;
use crate::Error;
use crate::units::{sl, units};

const HOW_TO_RUN_REL: &str = "HOW_TO_RUN.md";

/// `{ line, path?, note? }` of writing HOW_TO_RUN.md.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct HowToRun {
    pub line: JsString,
    pub path: Option<String>,
    pub note: Option<String>,
}

impl CampaignManager {
    pub fn set_campaign_spend_reader(&self, reader: CampaignSpendReader) {
        *self.campaign_spend.borrow_mut() = Some(reader);
    }

    pub fn set_project_history_recorder(&self, recorder: ProjectHistoryRecorder) {
        *self.project_history.borrow_mut() = Some(recorder);
    }

    /// Write HOW_TO_RUN.md at the project root and return the report line that names it. Every
    /// field is measured; an unmeasured one is written as "Unknown — <why>".
    pub(crate) fn write_how_to_run(&self, campaign: &Campaign) -> Result<HowToRun, Error> {
        let hygiene = assess_scene_hygiene(&self.project_root, &DefaultSceneHygieneIo)?;
        let version = read_unity_version(&self.project_root, read_file_utf8);

        // The GDD ON DISK, not the stored copy: that one is the intake snapshot.
        let mut gdd_text: Option<String> = None;
        let mut gdd_note: Option<String> = None;
        match campaign.gdd_path.as_deref().filter(|p| !p.is_empty()) {
            Some(path) => match read_file_utf8(&join(&[&self.project_root, path])) {
                Ok(text) => gdd_text = Some(text),
                Err(message) => {
                    gdd_note = Some(format!("`{path}` could not be read ({message})"));
                }
            },
            None => gdd_note = Some("no GDD path was recorded for this campaign".into()),
        }
        let gdd_text =
            gdd_text.or_else(|| campaign.gdd_text.as_ref().map(JsString::to_string_lossy));
        let core_loop = match &gdd_text {
            Some(text) => extract_core_loop(text)?,
            None => None,
        };
        if core_loop.is_none() && gdd_note.is_none() {
            let named = campaign.gdd_path.as_deref().unwrap_or("the GDD");
            gdd_note = Some(format!(
                "{named} names no core-mechanic field this could quote"
            ));
        }

        let last = campaign.milestones.last();
        let verdict = last
            .and_then(|m| m.evidence.test_verdict.as_ref())
            .map(JsString::to_string_lossy);
        let paths = |list: &[sb_acceptance::campaign::scene_hygiene::HygieneScene]| {
            list.iter().map(|s| s.path.clone()).collect()
        };
        let text = render_how_to_run(&HowToRunFacts {
            project_root: self.project_root.clone(),
            unity_version: version.version,
            unity_version_note: version.note,
            entry_scene: hygiene.entry.as_ref().map(|e| e.path.clone()),
            entry_objects: hygiene.entry.as_ref().map(|e| e.objects),
            entry_note: hygiene
                .refusal
                .as_ref()
                .map(|r| r.detail.clone())
                .or_else(|| hygiene.note.clone()),
            scaffolding: paths(&hygiene.scaffolding),
            unclassified: paths(&hygiene.unclassified),
            other_enabled: hygiene.other_enabled as f64,
            core_loop: core_loop.map(|c| c.to_string_lossy()),
            core_loop_note: gdd_note,
            gdd_path: campaign.gdd_path.clone(),
            suite_unfiltered: last.and_then(|m| m.evidence.test_verdict_unfiltered),
            suite_note: verdict
                .as_ref()
                .is_none_or(String::is_empty)
                .then(|| "the final sprint recorded no observed test verdict".to_owned()),
            // NEVER assumed: only what the recorded verdict names.
            test_platform: test_platform_from_verdict(verdict.as_deref())?.map(str::to_owned),
            suite_verdict: verdict,
        });

        let path = join(&[&self.project_root, HOW_TO_RUN_REL]);
        Ok(match std::fs::write(&path, text) {
            Ok(()) => HowToRun {
                path: Some(HOW_TO_RUN_REL.into()),
                line: format!(
                    "- `{HOW_TO_RUN_REL}` at the project root says the same in the project itself: \
                     Unity version, entry scene, how to play, and the command that re-runs the suite."
                )
                .into(),
                note: None,
            },
            Err(error) => {
                // Windows says "access denied" of a folder; Node says what it is.
                let error = if cfg!(windows) && std::path::Path::new(&path).is_dir() {
                    sb_log::node_fs::node_error("EISDIR")
                } else {
                    error
                };
                // A README that was not written must never be linked as if it were.
                let why = format!("{}, open '{path}'", sb_log::node_fs::reason(&error));
                HowToRun {
                    path: None,
                    note: Some(format!("{HOW_TO_RUN_REL} could not be written ({why})")),
                    line: format!(
                        "- ⚠️ `{HOW_TO_RUN_REL}` could NOT be written ({why}) — this report is the only copy."
                    )
                    .into(),
                }
            }
        })
    }

    /// Every settled milestone, and a settled campaign, as facts of the project history. The
    /// id is derived from the fact, so the table refuses the repeats.
    pub(crate) fn record_campaign_history(&self, campaign: &CampaignCell) -> Result<(), Error> {
        if self.project_history.borrow().is_none() {
            return Ok(());
        }
        let campaign = campaign.with(|c| c.campaign.clone());
        let revision: JsString = format!(
            "gdd-r{}",
            number_to_string(campaign.gdd_revision.unwrap_or(0.0))
        )
        .into();
        let owner = ProjectHistoryRecorderOwner {
            user_id: Some(campaign.user_id.as_str().into()),
            ..ProjectHistoryRecorderOwner::default()
        };
        let record = |input: ProjectHistoryRecorderInput| {
            safe_record_project_history(self.project_history.borrow().as_ref(), &input)
        };
        for milestone in &campaign.milestones {
            if !matches!(
                milestone.status,
                MilestoneStatus::Green | MilestoneStatus::Failed
            ) {
                continue;
            }
            let e = &milestone.evidence;
            let status = milestone.status.as_str();
            let attempts = number_to_string(milestone.budgets.attempts);
            let mut payload = Object::new();
            payload.insert("campaignId", Value::from(campaign.id.as_str()));
            payload.insert("milestoneId", Value::from(milestone.spec.id.as_str()));
            payload.insert("status", Value::from(status));
            payload.insert("attempts", Value::Number(milestone.budgets.attempts));
            if let Some(task) = e.task_id.as_deref().filter(|t| !t.is_empty()) {
                payload.insert("taskId", Value::from(task));
            }
            for (key, value) in [
                ("testVerdict", &e.test_verdict),
                ("commitNote", &e.commit_note),
            ] {
                if let Some(value) = value.as_ref().filter(|v| !v.is_empty()) {
                    payload.insert(key, Value::String(value.clone()));
                }
            }
            record(ProjectHistoryRecorderInput {
                kind: "milestone".to_owned(),
                summary: cat(&[
                    milestone.spec.title.units(),
                    &units(&format!(" — {status}")),
                ]),
                owner: Some(owner.clone()),
                version: Some(ProjectHistoryVersion {
                    campaign_revision: Some(revision.clone()),
                    commit_sha: e
                        .commits
                        .as_ref()
                        .and_then(|c| c.last())
                        .filter(|c| !c.is_empty())
                        .map(|c| c.as_str().into()),
                }),
                payload: Some(payload),
                project_id: None,
                dedupe_key: Some(
                    format!("{}:{}:{status}:{attempts}", campaign.id, milestone.spec.id).into(),
                ),
            })?;
        }
        if matches!(
            campaign.state,
            CampaignState::Done | CampaignState::Failed | CampaignState::Cancelled
        ) {
            let state = campaign.state.as_str();
            let green = campaign
                .milestones
                .iter()
                .filter(|m| m.status == MilestoneStatus::Green)
                .count();
            let mut payload = Object::new();
            payload.insert("campaignId", Value::from(campaign.id.as_str()));
            payload.insert("state", Value::from(state));
            payload.insert(
                "milestones",
                Value::Number(campaign.milestones.len() as f64),
            );
            payload.insert("green", Value::Number(green as f64));
            if let Some(error) = campaign.last_error.as_ref().filter(|e| !e.is_empty()) {
                payload.insert(
                    "lastError",
                    Value::String(JsString::from_units(sl(error.units(), 0, 500).to_vec())),
                );
            }
            record(ProjectHistoryRecorderInput {
                kind: "milestone".to_owned(),
                summary: format!("Campaign {} — {state}", campaign.id).into(),
                owner: Some(owner.clone()),
                version: Some(ProjectHistoryVersion {
                    campaign_revision: Some(revision),
                    commit_sha: None,
                }),
                payload: Some(payload),
                project_id: None,
                dedupe_key: Some(format!("{}:campaign:{state}", campaign.id).into()),
            })?;
        }
        Ok(())
    }
}
