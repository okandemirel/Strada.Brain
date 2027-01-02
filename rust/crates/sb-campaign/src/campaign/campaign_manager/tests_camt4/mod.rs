//! The original's whole-manager test files, run against the manager (unit W9-CAMT4): one module
//! per TypeScript file, with the driver they share here.

#![allow(clippy::unwrap_used)]

mod acceptance_in_prompt;
mod attached_design;
mod budget_wait;
mod coarse_clock;
mod compile_gate;
mod design_doc;
mod dispose;
mod entry_point;
mod gdd_discovery;
mod ledger_closure;
mod ledger_lifecycle;
mod prose_only;
mod reconnect;
mod repository_probes;
mod review_gate;
mod revive_words;
mod structure_in_prompt;
mod unattended_question;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::CampaignStorage;
use sb_acceptance::campaign::campaign_storage::codec::decode_milestone;
use sb_acceptance::campaign::model::{Campaign, CampaignState, DeliveryState};
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_sqlite::Db;

use super::tests_support;
pub(super) use super::tests_support::{FakePlanner, FakeTasks, gaps, js, plan, write};
use super::{CampaignCell, CampaignManager, CampaignManagerOptions, CampaignMessenger};

pub(super) fn lossy(text: &JsString) -> String {
    text.to_string_lossy()
}

/// A temporary directory of one test.
pub(super) fn temp() -> TempDir {
    TempDir::new().unwrap()
}

/// Runs a test body on the runtime.
pub(super) fn run_test(body: impl Future<Output = ()> + 'static) {
    sb_rt::run(body).unwrap();
}

/// `vi.waitFor`: waits until the state holds, up to 60 s of real time.
pub(super) async fn wait_for(what: &str, holds: impl FnMut() -> bool) {
    tests_support::wait_until(5.0, what, holds).await;
}

/// `vi.advanceTimersByTimeAsync`, under [`sb_rt::use_virtual_time`].
pub(super) async fn advance(ms: f64) {
    let until = sb_rt::date_now() + ms;
    while sb_rt::date_now() < until {
        sb_rt::sleep((until - sb_rt::date_now()).min(2_147_483_647.0)).await;
    }
}

/// One project on disk with its campaign store and the fakes, shared by the managers a test
/// builds on it.
pub(super) struct Rig {
    pub(super) dir: TempDir,
    pub(super) project: String,
    pub(super) db: Db,
    pub(super) storage: Rc<CampaignStorage>,
    pub(super) tasks: Rc<FakeTasks>,
    pub(super) planner: Rc<FakePlanner>,
    /// What the manager said, as `(chat, text)`.
    pub(super) told: Rc<RefCell<Vec<(String, String)>>>,
    pub(super) health: ProviderHealthRegistry,
}

impl Rig {
    /// The project is `sub` under a new temporary directory (`""`: that directory).
    pub(super) fn new(sub: &str) -> Rig {
        let dir = temp();
        let project = if sub.is_empty() {
            dir.path().to_string()
        } else {
            sb_js::path::join(&[&dir.path().to_string(), sub])
        };
        std::fs::create_dir_all(&project).unwrap();
        let db = Db::spawn().unwrap();
        let store = format!("{}/campaigns.db", dir.path());
        let storage = tests_support::open_storage(&db, &store);
        Rig {
            dir,
            project,
            db,
            storage,
            tasks: Rc::new(FakeTasks::stub()),
            planner: FakePlanner::probe(),
            told: Rc::default(),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        }
    }

    pub(super) fn path(&self, rel: &str) -> String {
        sb_js::path::join(&[&self.project, rel])
    }

    pub(super) fn said(&self) -> String {
        let told = self.told.borrow();
        told.iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The options of the original's `new CampaignManager({ storage, planner, taskManager,
    /// messenger, projectRoot })`.
    pub(super) fn options(&self) -> CampaignManagerOptions {
        let told = self.told.clone();
        let messenger: CampaignMessenger = Rc::new(move |chat_id, text| {
            told.borrow_mut().push((chat_id, lossy(&text)));
            Box::pin(async { Ok(()) })
        });
        let env = [
            ("TZ".to_owned(), "UTC".to_owned()),
            ("HOME".to_owned(), self.dir.path().to_string()),
        ]
        .into_iter()
        .collect();
        let seed = Rc::new(Cell::new(0.0));
        CampaignManagerOptions {
            storage: self.storage.clone(),
            planner: self.planner.clone(),
            task_manager: self.tasks.clone(),
            messenger,
            project_root: self.project.clone(),
            health: self.health.clone(),
            env,
            db: self.db.clone(),
            random: Rc::new(move || {
                seed.set((seed.get() + 0.137) % 1.0);
                seed.get()
            }),
            implementation_revive_delay_ms: None,
            vision_provider: None,
            verify_compile: None,
            receipts_expected: None,
            build_player: None,
            run_playmode_suite: None,
            delivery_resume_delay_ms: None,
            run_player: None,
            device_installer: None,
            attach: None,
            independent_reviewer: None,
            max_requirement_rows: None,
            max_milestone_attempts: None,
            max_draft_attempts: None,
            approval_timeout_ms: None,
            retry_adoption_grace_ms: None,
            completed_settle_delay_ms: None,
            milestone_time_box_ms: None,
            project_lock_timeout_ms: None,
            style_analysis: None,
            acceptance_author: None,
            run_acceptance_suite: None,
            scope_gate_mode: None,
        }
    }

    pub(super) fn manager(&self) -> Rc<CampaignManager> {
        CampaignManager::new(self.options())
    }

    pub(super) fn get(
        &self,
        id: &str,
    ) -> sb_acceptance::campaign::campaign_storage::StoredCampaign {
        self.storage.get(id).unwrap().unwrap()
    }

    pub(super) fn save(&self, campaign: &Campaign) {
        self.storage.save(&campaign.clone().into()).unwrap();
    }

    /// Changes the stored campaign, as `storage.get` then `storage.save` does.
    pub(super) fn change(&self, id: &str, change: impl FnOnce(&mut Campaign)) {
        let mut stored = self.get(id);
        change(&mut stored);
        self.storage.save(&stored).unwrap();
    }

    /// A campaign object literal of this project, in `state`.
    pub(super) fn campaign(&self, id: &str, state: CampaignState) -> Campaign {
        let now = sb_rt::date_now();
        Campaign {
            id: id.to_owned(),
            chat_id: "chat-1".into(),
            channel_type: "cli".into(),
            user_id: "user-1".into(),
            conversation_id: None,
            project_root: self.project.clone(),
            state,
            idea_text: None,
            started_from: None,
            gdd_path: None,
            gdd_to_confirm: None,
            plan_coverage: None,
            gdd_text: None,
            gdd_sha256: None,
            gdd_revision: None,
            draft_task_id: None,
            draft_attempts: 0.0,
            draft_deferred_since: None,
            milestones: Vec::new(),
            current_milestone: 0.0,
            created_at: now,
            updated_at: now,
            last_error: None,
            auto_revive_at: None,
            stop_requested_at: None,
            stop_generation: None,
            requirements: None,
            requirements_unreadable: None,
            check_faults: None,
            scope_gate_since: None,
            delivery: DeliveryState::default(),
        }
    }
}

/// A milestone as its row of `milestones_json` reads.
pub(super) fn milestone(json: &str) -> sb_acceptance::campaign::model::CampaignMilestone {
    let value: Value = sb_js::json::parse(json).unwrap();
    decode_milestone(&value)
}

/// A campaign as the handlers share it.
pub(super) fn cell(campaign: Campaign) -> CampaignCell {
    CampaignCell::new(campaign.into())
}

/// `expect(text).toMatch(/pattern/flags)`.
pub(super) fn matches(text: &str, pattern: &str, flags: &str) -> bool {
    sb_js::Regex::new(pattern, flags)
        .unwrap()
        .test(text)
        .unwrap()
}
