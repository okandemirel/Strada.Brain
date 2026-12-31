//! `src/campaign/campaign-cost-attribution.test.ts`: what a campaign cost includes its own
//! planning. The manager, the planner, the style analysis, the process ledger and the cost
//! ledger over daemon storage are the real ones; the providers are scripted.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_app::core::bootstrap_spend_counters::BudgetLedger;
use sb_app::core::budget_storage::{BudgetBus, BudgetDaemonStorage};
use sb_budget::agents::providers::billed_call::install_provider_usage_ledger;
use sb_budget::budget::unified_budget_manager::{BudgetProcessOptions, UnifiedBudgetManager};
use sb_campaign::campaign::campaign_manager::tasks::{CampaignTasks, SettleListener};
use sb_campaign::campaign::campaign_manager::{
    CampaignManager, CampaignManagerOptions, CampaignMessenger,
};
use sb_campaign::campaign::campaign_planner::CampaignPlanner;
use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_engine::agent_core::engine::accounting::{
    ProviderUsageLedgerDeps, create_provider_usage_ledger,
};
use sb_js::JsString;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_replay::TempDir;
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_sqlite::Db;
use sb_tasks::tasks::task_manager::SubmitOptions;
use sb_testkit::tests::helpers::usage_ledger_harness::{ScriptedReply, scripted_provider, usage};
use sb_unity::agents::style::style_analysis::StyleAnalysis;
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

const GDD: &str = "# Tide Courier — Game Design Document\n\n## 1. Sailing\nThe courier boat sails between buoys; its speed stays between 3 and 6 knots.\n\n## 2. Storms\nA storm wave knocks one parcel overboard.\n\n## 3. Art Direction\nWatercolour sea in deep teal and sand, with soft paper texture and no outlines.";

const LADDER: &str = r#"{"milestones":[{"title":"Sail the buoys","prompt":"Build the courier boat's sailing between buoys with the speed band from the design.","coveredSections":["Sailing"],"deliverables":["scene"]},{"title":"Storm waves","prompt":"Add storm waves that knock one parcel overboard, and the parcel counter.","coveredSections":["Storms","Art Direction"],"deliverables":["wave prefab"]}],"excluded":[]}"#;

const STYLE: &str = r##"{"family":"painterly","pipeline":"sprite-native","proportions":{"widthScale":1,"headScale":1},"palette":["#1f5f6b","#e6d3a3","#f4efe4"],"outline":{"width":0,"color":"#000000"},"shading":"flat","references":[],"notes":"Watercolour sea with soft paper texture."}"##;

/// A task manager that takes what is submitted and keeps it running.
#[derive(Default)]
struct Tasks {
    submitted: RefCell<Vec<JsString>>,
}

impl CampaignTasks for Tasks {
    fn submit(
        &self,
        chat_id: &str,
        channel_type: &str,
        prompt: &JsString,
        _options: SubmitOptions,
    ) -> Result<Task, AppError> {
        self.submitted.borrow_mut().push(prompt.clone());
        let now = sb_rt::date_now();
        Ok(Task {
            id: format!("task_{}", self.submitted.borrow().len()),
            chat_id: chat_id.to_owned(),
            channel_type: channel_type.to_owned(),
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: TaskStatus::Executing,
            prompt: prompt.clone(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: now,
            updated_at: now,
            cancel_reason: None,
            completed_at: None,
            parent_id: None,
            origin: None,
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
            estimated_cost_usd: None,
        })
    }

    fn get_status(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }

    fn find_latest_lineage_task(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        Ok(Some(task_id.to_owned()))
    }

    fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, AppError> {
        Ok(root_id == task_id)
    }

    fn lineage_has_deliberate_stop(&self, _task_id: &str) -> Result<bool, AppError> {
        Ok(false)
    }

    fn list_live_in_lineage(&self, _task_id: &str) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }

    fn list_tasks(&self, _chat_id: &str, _limit: f64) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }

    fn cancel(&self, _task_id: &str, _reason: Option<TaskCancelReason>) -> Result<bool, AppError> {
        Ok(false)
    }

    fn resume_task(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }

    fn retry_task(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }

    fn prior_progress_summary(&self, _task_id: &str) -> Result<JsString, AppError> {
        Ok(JsString::new())
    }

    fn on(&self, _event: &'static str, _listener: SettleListener) -> u64 {
        0
    }

    fn off(&self, _event: &'static str, _id: u64) {}
}

fn reply(text: &str, input: f64, output: f64) -> ScriptedReply {
    ScriptedReply::Reply {
        text: text.into(),
        usage: Some(usage(input, output)),
    }
}

fn price(input: f64, output: f64) -> f64 {
    estimate_cost_with_cache(
        &CacheableTokenUsage {
            input_tokens: input,
            output_tokens: output,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
            model: None,
        },
        "deepseek",
    )
}

#[test]
fn the_style_analysis_and_planning_a_real_campaign_start_makes_are_booked_to_that_campaign_and_counted_by_sum_budget_for_campaign()
 {
    sb_rt::run(async {
        let dir = TempDir::new().unwrap();
        sb_log::create_logger("error", &format!("{}/test.log", dir.path())).unwrap();
        let root = format!("{}/project", dir.path());
        std::fs::create_dir_all(format!("{root}/docs")).unwrap();

        let db = Db::spawn().unwrap();
        let daemon_path = format!("{}/daemon.db", dir.path());
        let daemon = Rc::new(DaemonStorage::new(db.clone(), daemon_path.clone()));
        daemon.initialize().unwrap();
        daemon.migrate_budget_source().unwrap();
        let budget = Rc::new(UnifiedBudgetManager::new(
            Rc::new(BudgetDaemonStorage(daemon.clone())),
            Rc::new(BudgetBus(sb_rt::Bus::new(|_| {}, sb_rt::date_now))),
            None,
            BudgetProcessOptions::default(),
        ));
        let limiter = Rc::new(RateLimiter::new(RateLimitOptions::default(), None).unwrap());
        install_provider_usage_ledger(Some(create_provider_usage_ledger(
            ProviderUsageLedgerDeps {
                metrics: Some(Rc::new(MetricsCollector::new())),
                rate_limiter: Some(limiter as _),
                budget: Some(Rc::new(BudgetLedger(budget))),
            },
        )));

        let storage = Rc::new(
            CampaignStorage::new(
                db.clone(),
                &format!("{}/campaigns.db", dir.path()),
                CampaignStorageOptions::default(),
            )
            .unwrap(),
        );
        let tasks = Rc::new(Tasks::default());
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        let planner_provider = Rc::new(scripted_provider(
            "deepseek",
            vec![reply(LADDER, 1200.0, 340.0)],
            false,
        ));
        let style_provider = Rc::new(scripted_provider(
            "deepseek",
            vec![reply(STYLE, 900.0, 120.0)],
            false,
        ));
        let planner = CampaignPlanner::new(
            Some(planner_provider.clone()),
            Some(false),
            health.clone(),
        );
        let style = StyleAnalysis::new(Some(style_provider.clone()), Some(false));
        let messenger: CampaignMessenger = Rc::new(|_, _| Box::pin(async { Ok(()) }));
        let env = [("HOME".to_owned(), dir.path().to_string())]
            .into_iter()
            .collect();
        let seed = Rc::new(Cell::new(0.0));
        let manager = CampaignManager::new(CampaignManagerOptions {
            storage,
            planner: Rc::new(planner),
            task_manager: tasks.clone(),
            messenger,
            project_root: root,
            health,
            env,
            db,
            random: Rc::new(move || {
                seed.set((seed.get() + 0.137) % 1.0);
                seed.get()
            }),
            style_analysis: Some(Rc::new(style)),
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
            acceptance_author: None,
            run_acceptance_suite: None,
            scope_gate_mode: None,
        });

        let context = sb_campaign::campaign::campaign_manager::commands::CampaignContext {
            chat_id: "chat-1".into(),
            channel_type: "cli".into(),
            user_id: "owner-1".into(),
            conversation_id: None,
        };
        let campaign = manager
            .start_from_gdd(&context, &GDD.into(), Some("docs/GDD.md"))
            .unwrap();
        let id = campaign.with(|c| c.id.clone());
        let started = Instant::now();
        while tasks.submitted.borrow().is_empty() {
            assert!(started.elapsed() < Duration::from_secs(60), "no sprint");
            sb_rt::sleep(5.0).await;
        }

        let planned = planner_provider.calls().len();
        let calls = planned + style_provider.calls().len();
        assert!(planned > 0);
        assert_eq!(style_provider.calls().len(), 1);
        let ledger = sb_sqlite::open_database(&daemon_path).unwrap();
        let rows = sb_sqlite::all(
            &ledger,
            "SELECT trigger_name AS purpose, campaign_id AS campaignId FROM budget_entries ORDER BY id",
            &[],
        )
        .unwrap();
        // One row per provider call, every one of them this campaign's.
        assert_eq!(rows.len(), calls);
        let field = |key: &str| -> std::collections::BTreeSet<String> {
            rows.iter()
                .map(|r| r.get(key).and_then(|v| v.as_str()).unwrap().to_string_lossy())
                .collect()
        };
        assert_eq!(
            field("purpose").into_iter().collect::<Vec<_>>(),
            ["campaign-planning", "style-analysis"]
        );
        assert_eq!(
            field("campaignId").into_iter().collect::<Vec<_>>(),
            std::slice::from_ref(&id)
        );
        // …so the campaign's cost is what the ledger holds, not 0 entries.
        let cost = daemon.sum_budget_for_campaign(&id).unwrap();
        #[allow(clippy::cast_precision_loss)] // a few calls
        let calls_counted = calls as f64;
        assert_eq!(cost.entries, calls_counted);
        #[allow(clippy::cast_precision_loss)] // a few calls
        let priced = planned as f64 * price(1200.0, 340.0) + price(900.0, 120.0);
        assert!(priced != 0.0);
        assert!((cost.total_usd - priced).abs() < 5e-13);
        assert!((cost.total_usd - daemon.sum_budget_since(0.0).unwrap()).abs() < 5e-13);

        let _ = manager.dispose();
        install_provider_usage_ledger(None);
    })
    .unwrap();
}
