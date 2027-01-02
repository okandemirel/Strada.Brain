//! What the product hands one crate as another's collaborator, over the real things
//! (unit W12-APP2, F197.4).

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[path = "w10_boot3_support/providers.rs"]
mod support;

use std::rc::Rc;

use sb_acceptance::campaign::acceptance_author::{
    AcceptanceAuthor, AcceptanceAuthorOptions, ConfiguredWriter,
};
use sb_acceptance::campaign::acceptance_files::harness_api_doc;
use sb_acceptance::campaign::scope_types::{
    AcceptanceAuthorLike, AcceptanceWriteContext, RequirementKind, RequirementRow,
    RequirementSource, RequirementStatus, RowSpan,
};
use sb_app::core::bootstrap_stages::stage_runtime::task_runtime::writer_source;
use sb_app::core::budget_storage::BudgetDaemonStorage;
use sb_budget::budget::budget_config_store::BudgetConfigUpdate;
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::agents::providers::selection::run_evidence::{RunChanged, RunEvidence};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_providers::agents::providers::selection::model_verdicts::judged_success;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_verify::agents::providers::selection::run_evidence::{TraceCall, run_evidence};

// ── the acceptance writer over the production provider manager ──────────────

/// One requirement with nothing yet done about it.
fn row() -> RequirementRow {
    RequirementRow {
        rid: "R-1".to_owned(),
        encoded: "The lamp counts its hours.".into(),
        label: None,
        text: "The lamp counts its hours.".into(),
        section: "Lamps".into(),
        section_path: None,
        section_number: Some("1".into()),
        line: 1.0,
        span: RowSpan {
            start: 10.0,
            end: 19.0,
        },
        kind: RequirementKind::Rule,
        source: RequirementSource::Extracted,
        bounds: None,
        owner: None,
        ownership: Vec::new(),
        status: RequirementStatus::Open,
        excluded_because: None,
        waiver: None,
        checks: Vec::new(),
        last: None,
        gdd_sha256: "e".repeat(64),
        gdd_revision: 1.0,
        stored: Default::default(),
    }
}

#[test]
fn the_acceptance_author_picks_and_asks_a_writer_of_the_real_provider_manager() {
    let dir = sb_replay::TempDir::new().unwrap();
    let root = dir.path();
    sb_rt::run(async move {
        let providers = support::providers(&root, &["openai", "deepseek"]);
        let candidates = providers.manager.list_execution_candidates(None).unwrap();
        let [worker, other] = candidates.as_slice() else {
            panic!("two candidates");
        };
        // The configured writer is the worker's own model, so the next one is taken.
        let author = AcceptanceAuthor::new(AcceptanceAuthorOptions {
            providers: writer_source(providers.manager.clone()),
            configured: Some(ConfiguredWriter {
                provider: worker.name.clone(),
                model: Some(worker.default_model.clone()),
            }),
            is_healthy: Rc::new(|_| true),
            streaming: Some(false),
        });
        let rows = [row()];
        let context = AcceptanceWriteContext {
            milestone_id: "m1".to_owned(),
            worker_models: vec![worker.default_model.clone()],
            harness_doc: harness_api_doc(None).as_str().into(),
            surface_digest: "public class Lamp".into(),
            max_calls: None,
            rows: None,
        };
        let result = author.write(&rows, &context).await.unwrap();

        let writer = result.writer.unwrap();
        assert_eq!(
            (&writer.provider, &writer.model),
            (&other.name, &other.default_model)
        );
        // The wire's reply cannot be read, so it is asked twice, both times of that model.
        assert_eq!(
            *providers.wire.models.borrow(),
            [other.default_model.clone(), other.default_model.clone()]
        );
        assert_eq!(result.faulted.len(), 1);
        assert_eq!(result.faulted[0].cause.as_str(), "unparseable");
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

// ── a budget reservation an older version left ──────────────────────────────

struct NoEvents;

impl BudgetEventBus for NoEvents {
    fn emit(&self, _: BudgetEvent) -> Result<(), sb_contracts::AppError> {
        Ok(())
    }
}

/// `budget_reservations` before it had the column `owner_generation`.
const OLD_TABLE: &str = "CREATE TABLE budget_reservations (
  id TEXT PRIMARY KEY,
  source TEXT NOT NULL,
  source_id TEXT,
  estimate_usd REAL NOT NULL,
  charged_usd REAL NOT NULL DEFAULT 0,
  owner_pid INTEGER NOT NULL,
  owner_host TEXT,
  created_at INTEGER NOT NULL,
  claim_seq INTEGER,
  last_activity_at INTEGER
)";

#[test]
fn a_reservation_without_an_owner_generation_is_freed_after_an_upgrade() {
    let dir = sb_replay::TempDir::new().unwrap();
    let path = dir.join("daemon.db");
    // The file as that version left it: the other tables of today, and the old one.
    let fresh = |path: &str| {
        let storage = DaemonStorage::new(sb_sqlite::Db::spawn().unwrap(), path);
        storage.initialize().unwrap();
        storage
    };
    drop(fresh(&path));
    {
        let old = sb_sqlite::Connection::open(&path).unwrap();
        old.execute_batch("DROP TABLE budget_reservations").unwrap();
        old.execute_batch(OLD_TABLE).unwrap();
        // Of this very process id: only the registration of the new run says it is gone.
        old.execute_batch(&format!(
            "INSERT INTO budget_reservations (id, source, estimate_usd, owner_pid, created_at)
             VALUES ('left', 'chat', 0.75, {}, {})",
            std::process::id(),
            sb_rt::date_now()
        ))
        .unwrap();
    }

    sb_rt::run(async move {
        let storage = Rc::new(fresh(&path));
        let manager = UnifiedBudgetManager::new(
            Rc::new(BudgetDaemonStorage(storage.clone())),
            Rc::new(NoEvents),
            Some(Rc::new(|_: &str| None)),
            Default::default(),
        );
        manager
            .update_config(&BudgetConfigUpdate {
                daily_limit_usd: Some(1.0),
                ..BudgetConfigUpdate::default()
            })
            .unwrap();
        manager.reserve(0.1, BudgetSource::Chat, None).unwrap();
        let reconciled = manager.reconcile_orphaned_reservations().unwrap();
        // Freed of its owner: what was not billed of it is booked as an estimate, once.
        assert_eq!(reconciled.orphans, 1);
        assert_eq!(reconciled.estimated_usd, Some(0.75));
        let rows = storage.list_budget_reservations().unwrap();
        let left = rows.iter().find(|row| row.id == "left").unwrap();
        assert!(left.reconciled_at.is_some());
        assert_eq!(
            manager.reconcile_orphaned_reservations().unwrap().orphans,
            0
        );
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

// ── the model verdicts over the real evidence of a run ──────────────────────

fn evidence(report: &str, tools: &[(&str, bool)], files: &[&str]) -> RunEvidence {
    let tools: Vec<TraceCall> = tools
        .iter()
        .map(|(name, success)| TraceCall {
            tool_name: (*name).to_owned(),
            success: *success,
        })
        .collect();
    let files: Vec<JsString> = files.iter().map(|file| JsString::from(*file)).collect();
    run_evidence(&JsString::from(report), &tools, &files).unwrap()
}

/// Every run the verdict cases of `sb-providers` are held to, read by `sb-verify`.
#[test]
fn the_verdict_cases_get_the_same_evidence_from_the_real_reader() {
    let recorded = json::parse(sb_replay::fixture_str!(
        "sb-providers/W3-PRV4/run-evidence.json"
    ))
    .unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_string_lossy();
    let runs = recorded.as_array().unwrap();
    assert!(runs.len() > 20);
    for run in runs {
        let report = text(run.get("report").unwrap());
        let tools: Vec<(String, bool)> = run
            .get("tools")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|tool| {
                let tool = tool.as_array().unwrap();
                (text(&tool[0]), tool[1] == Value::Bool(true))
            })
            .collect();
        let tools: Vec<(&str, bool)> = tools.iter().map(|(n, s)| (n.as_str(), *s)).collect();
        let files: Vec<String> = run
            .get("files")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(text)
            .collect();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let read = evidence(&report, &tools, &files);
        let want = run.get("evidence").unwrap();
        let flag = |name| want.get(name) == Some(&Value::Bool(true));
        assert_eq!(
            (read.admits, read.undone, read.claims),
            (flag("admits"), flag("undone"), flag("claims")),
            "{report}"
        );
        let changed = match read.changed {
            RunChanged::Yes => "yes",
            RunChanged::No => "no",
            RunChanged::Unknown => "unknown",
        };
        assert_eq!(changed, text(want.get("changed").unwrap()), "{report}");
    }
}

/// The two assertions that had only recorded evidence to stand on.
#[test]
fn an_explanation_admits_nothing_and_a_failed_call_changes_nothing() {
    let explanation = "We cannot call this from a worker thread, so the value is cached.";
    assert!(!evidence(explanation, &[], &[]).admits);
    let failed = evidence("Done.", &[("file_write", false)], &[]);
    assert!(failed.changed == RunChanged::No);
    assert_eq!(judged_success("implementation", Some(&failed)), Some(false));
}
