//! `src/campaign/scope-settle-manager.test.ts`: the settle path under the scope gate, over a
//! real database and a real git project, with a scripted test writer, suite runner and planner.
//! The one case of that file about the proof wording is in `tests_ported.rs`. Every document,
//! row and label here is invented.

#![allow(clippy::unwrap_used)]

mod gate;
mod last_milestone;
mod modes;
mod repairs;
mod review;
mod timebox;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, StoredCampaign};
use sb_acceptance::campaign::model::CampaignMilestone;
use sb_acceptance::campaign::plan_schema::{MilestoneLadder, MilestonePlan, PlannedLadder};
use sb_acceptance::campaign::scope_types::{
    ACCEPTANCE_DIR, AcceptanceAuthorLike, AcceptanceCheckBody, AcceptanceCheckRef,
    AcceptanceCompileError, AcceptanceSource, AcceptanceSuiteRunner, AcceptanceUnbound,
    AcceptanceWriteContext, AcceptanceWriteFault, AcceptanceWriteFaultCause, AcceptanceWriteResult,
    AcceptanceWriter, GreenReason, GreenReasonCode, RequirementRow, ScopeGateMode,
    ScopeVerdictRecord, SuiteAnswer, WriterIndependence,
};
use sb_budget::campaign::campaign_billing::{campaign_billing, planning_billing};
use sb_contracts::AppError;
use sb_contracts::tasks::test_verdict::{TaskRunIntegrity, TaskTestVerdict};
use sb_contracts::tasks::types::TaskStatus;
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::tasks::test_verdict::{TestEvidence, derive_test_verdict};
use sb_replay::TempDir;
use sb_sqlite::Db;
use sb_values::agents::autonomy::terminal_key::{RunIntegrity, RunIntegritySource};

pub(super) use sb_values::agents::autonomy::terminal_key::TerminalKey;

use super::commands::CampaignContext;
use super::planning::CampaignPlanning;
use super::scope_service::CompileVerdict;
use super::tests_support::{
    FakeTasks, Surroundings, bare_options, git, iso_now, js, open_storage, wait_until, write,
};
use super::{CampaignManager, CampaignManagerOptions, CampaignMessenger};
use crate::Error;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};

pub(super) const GDD: &str = "# Ember Ferry — Game Design Document\n\
\n\
## 1. Overview\n\
A small ferry carries lanterns across a dark lake.\n\
\n\
## 2. Crossing Law\n\
EF-1: The ferry must stop at every lit pier.\n\
EF-2: A rider must board only from a lit pier.\n\
EF-3: The ferry must never sink while a rider is aboard.\n\
\n\
## 3. Screens\n\
### 3.1 Dock Menu\n\
The dock menu must show a Launch button.\n";

type Rung = (&'static str, &'static str, &'static [&'static str]);

pub(super) const LADDER: &[Rung] = &[
    (
        "Sprint A — Rules",
        "build the ferry's rules",
        &["Crossing Law"],
    ),
    ("Sprint B — Mood", "build the lake's mood", &["Overview"]),
    ("Sprint C — Screens", "build the dock menu", &["Screens"]),
];

pub(super) const ONE_RUNG: &[Rung] = &[(
    "Sprint A — Everything",
    "build the ferry game",
    &["Crossing Law", "Screens"],
)];

/// A name no game declares: a check body that uses it does not compile.
pub(super) const DOES_NOT_COMPILE: &str = "FerryPierThatDoesNotExist";
pub(super) const WORKER_MODEL: &str = "worker-model-1";
const NO_SERVICE: &str = "[strada-acceptance:no-service] IFerryDock is not registered";

pub(super) fn checker() -> AcceptanceWriter {
    AcceptanceWriter {
        provider: "checker".into(),
        model: "checker-model-1".into(),
        independence: WriterIndependence::DifferentModel,
    }
}

pub(super) fn worker_writer() -> AcceptanceWriter {
    AcceptanceWriter {
        provider: "worker".into(),
        model: WORKER_MODEL.into(),
        independence: WriterIndependence::SameModel,
    }
}

// ---------------------------------------------------------------- the fake test writer

type PerRow = Box<dyn Fn(&RequirementRow) -> Option<String>>;
type Regenerate = Box<dyn Fn(&RequirementRow, &[JsString]) -> AcceptanceWriteResult>;

/// What the fake writer was asked, and what it was told to answer otherwise.
#[derive(Default)]
pub(super) struct Script {
    pub(super) writer: Option<AcceptanceWriter>,
    pub(super) unbound: Option<PerRow>,
    pub(super) faulted: Option<PerRow>,
    /// The body a repair returns, when not the default one.
    pub(super) repaired: Option<PerRow>,
    /// `regenerate` of a case's own.
    pub(super) regenerate: Option<Regenerate>,
    /// Where `write` and `regenerate` name the campaign in billing scope.
    pub(super) seen: Option<Rc<Seen>>,
}

#[derive(Default)]
pub(super) struct Author {
    script: Script,
    pub(super) writes: Cell<usize>,
    /// The label and the problems of each `regenerate`.
    pub(super) regenerated: RefCell<Vec<(String, Vec<String>)>>,
    pub(super) repair_compiles: Cell<usize>,
    pub(super) rebinds: Cell<usize>,
    /// The label and the reason of each `revise`.
    pub(super) revised: RefCell<Vec<(String, String)>>,
}

pub(super) fn label_of(row: &RequirementRow) -> String {
    row.label
        .as_ref()
        .map_or_else(|| row.rid.clone(), JsString::to_string_lossy)
}

pub(super) fn check_body(rid: &str, body: &str) -> AcceptanceCheckBody {
    AcceptanceCheckBody {
        rid: rid.to_owned(),
        setup: None,
        act: None,
        observe: None,
        body: Some(js(body)),
    }
}

fn default_body(row: &RequirementRow) -> String {
    format!(
        "global::NUnit.Framework.Assert.That(PlaythroughView != null, \"{}\");",
        label_of(row)
    )
}

impl Author {
    pub(super) fn new() -> Rc<Self> {
        Self::scripted(Script::default())
    }

    pub(super) fn scripted(script: Script) -> Rc<Self> {
        Rc::new(Self {
            script,
            ..Self::default()
        })
    }

    fn called(&self, name: &'static str) {
        if let Some(seen) = &self.script.seen {
            seen.call(name);
        }
    }

    fn writer(&self) -> AcceptanceWriter {
        self.script.writer.clone().unwrap_or_else(checker)
    }

    fn answer(
        &self,
        checks: Vec<AcceptanceCheckBody>,
        unbound: Vec<AcceptanceUnbound>,
        faulted: Vec<AcceptanceWriteFault>,
    ) -> AcceptanceWriteResult {
        AcceptanceWriteResult {
            checks,
            unbound,
            faulted,
            writer: Some(self.writer()),
            calls: 1.0,
            disclosure: None,
        }
    }

    fn repair(&self, row: &RequirementRow) -> AcceptanceWriteResult {
        let body = self
            .script
            .repaired
            .as_ref()
            .and_then(|repaired| repaired(row))
            .unwrap_or_else(|| format!("{} // repaired", default_body(row)));
        self.answer(vec![check_body(&row.rid, &body)], Vec::new(), Vec::new())
    }
}

#[async_trait::async_trait(?Send)]
impl AcceptanceAuthorLike for Author {
    async fn write(
        &self,
        rows: &[RequirementRow],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        self.called("write");
        self.writes.set(self.writes.get() + 1);
        let (mut checks, mut unbound, mut faulted) = (Vec::new(), Vec::new(), Vec::new());
        for row in rows {
            let missing = self.script.unbound.as_ref().and_then(|of| of(row));
            let fault = self.script.faulted.as_ref().and_then(|of| of(row));
            if let Some(missing) = missing {
                unbound.push(AcceptanceUnbound {
                    rid: row.rid.clone(),
                    missing_observable: js(&missing),
                });
            } else if let Some(fault) = fault {
                faulted.push(AcceptanceWriteFault {
                    rid: row.rid.clone(),
                    cause: AcceptanceWriteFaultCause::Lint,
                    problems: vec![js(&fault)],
                });
            } else {
                checks.push(check_body(&row.rid, &default_body(row)));
            }
        }
        Ok(self.answer(checks, unbound, faulted))
    }

    async fn regenerate(
        &self,
        row: &RequirementRow,
        problems: &[JsString],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        self.called("regenerate");
        self.regenerated.borrow_mut().push((
            label_of(row),
            problems.iter().map(JsString::to_string_lossy).collect(),
        ));
        Ok(match &self.script.regenerate {
            Some(regenerate) => regenerate(row, problems),
            None => self.repair(row),
        })
    }

    async fn repair_compile(
        &self,
        _file: &AcceptanceSource,
        _errors: &[AcceptanceCompileError],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        self.repair_compiles.set(self.repair_compiles.get() + 1);
        Ok(self.answer(Vec::new(), Vec::new(), Vec::new()))
    }

    async fn rebind(
        &self,
        row: &RequirementRow,
        _body: &JsString,
        _surface: &JsString,
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        self.rebinds.set(self.rebinds.get() + 1);
        Ok(self.repair(row))
    }

    async fn revise(
        &self,
        row: &RequirementRow,
        _body: &JsString,
        reason: &JsString,
        _failure_message: &JsString,
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        self.revised
            .borrow_mut()
            .push((label_of(row), reason.to_string_lossy()));
        Ok(self.repair(row))
    }

    fn describe(&self) -> String {
        let writer = self.writer();
        format!("{}:{}", writer.provider, writer.model)
    }
}

// ---------------------------------------------------------------- the fake planner

/// `planMilestones` answers the ladder, `complete` no rows, the audit nothing and the resolver
/// nothing open. `seen` names the campaign in billing scope as each call starts.
#[derive(Default)]
pub(super) struct Planner {
    ladder: Vec<Rung>,
    pub(super) seen: Rc<Seen>,
}

#[derive(Default)]
pub(super) struct Seen(pub(super) RefCell<Vec<(&'static str, Option<String>)>>);

impl Seen {
    pub(super) fn call(&self, name: &'static str) {
        self.0
            .borrow_mut()
            .push((name, campaign_billing(planning_billing()).campaign_id));
    }
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for Planner {
    async fn plan_milestones(
        &self,
        _gdd_text: &JsString,
        _gdd_path: Option<&JsString>,
        _style_note: Option<&JsString>,
        _scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        self.seen.call("planMilestones");
        let milestones: Vec<MilestonePlan> = self
            .ladder
            .iter()
            .map(|(title, prompt, sections)| MilestonePlan {
                title: js(title),
                prompt: js(prompt),
                covered_sections: sections.iter().map(|s| js(s)).collect(),
                deliverables: Vec::new(),
            })
            .collect();
        let size = milestones.len() as f64;
        Ok(PlannedLadder {
            ladder: MilestoneLadder {
                milestones,
                excluded: Vec::new(),
            },
            uncovered_sections: Vec::new(),
            total_sections: 0.0,
            min_milestones: size,
            max_milestones: size,
        })
    }

    fn has_complete(&self) -> bool {
        true
    }

    async fn complete(&self, _system: &str, _user: &JsString) -> Result<JsString, Error> {
        self.seen.call("complete");
        Ok(js(r#"{"rows":[]}"#))
    }

    async fn resolve_coverage_gaps(
        &self,
        _gdd_text: &JsString,
        _requirements: &[JsString],
        _milestones: &[CoverageMilestone],
        _options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        self.seen.call("resolveCoverageGaps");
        Ok(super::tests_support::gaps(&[], &[], &[]))
    }

    async fn audit_coverage(
        &self,
        _gdd_text: &JsString,
        _milestones: &[CoverageMilestone],
        _options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        self.seen.call("auditCoverage");
        Ok(Vec::new())
    }
}

// ---------------------------------------------------------------- `build()`

type Labelled = Rc<dyn Fn(&str) -> bool>;

/// `extra` of `build(mode, extra)`.
pub(super) struct Build {
    pub(super) mode: ScopeGateMode,
    pub(super) author: Rc<Author>,
    pub(super) failing: Labelled,
    /// Every failure says the game registers no such service.
    pub(super) no_service: bool,
    pub(super) ladder: &'static [Rung],
    pub(super) git: bool,
    /// The worker's change leaves the checks' unchanged bytes unable to compile.
    pub(super) worker_broke: Rc<dyn Fn() -> bool>,
    /// The planner's and the writer's billing log.
    pub(super) seen: Rc<Seen>,
}

impl Build {
    pub(super) fn new(mode: ScopeGateMode) -> Self {
        Self {
            mode,
            author: Author::new(),
            failing: Rc::new(|_| false),
            no_service: false,
            ladder: LADDER,
            git: true,
            worker_broke: Rc::new(|| false),
            seen: Rc::default(),
        }
    }

    pub(super) fn on() -> Self {
        Self::new(ScopeGateMode::On)
    }

    pub(super) fn author(mut self, author: Rc<Author>) -> Self {
        self.author = author;
        self
    }

    pub(super) fn failing(mut self, failing: impl Fn(&str) -> bool + 'static) -> Self {
        self.failing = Rc::new(failing);
        self
    }

    /// EF-1 fails, naming a missing service, until its check is written again.
    pub(super) fn unregistered_until_regenerated(mut self) -> Self {
        let author = self.author.clone();
        self.no_service = true;
        self.failing(move |label| label == "EF-1" && author.regenerated.borrow().is_empty())
    }

    pub(super) fn one_rung(mut self) -> Self {
        self.ladder = ONE_RUNG;
        self
    }

    pub(super) fn harness(self) -> Harness {
        self.harness_with(|_, _| {})
    }

    pub(super) fn harness_with(
        self,
        options: impl FnOnce(&mut CampaignManagerOptions, &str),
    ) -> Harness {
        let dir = TempDir::new().unwrap();
        let root = format!("{}/project", dir.path());
        std::fs::create_dir_all(format!("{root}/docs")).unwrap();
        write(
            format!("{root}/Packages/manifest.json"),
            r#"{"dependencies":{"com.strada.core":"1.0.0"}}"#,
        );
        write(
            format!("{root}/Assets/Game/Ferry.Game.asmdef"),
            r#"{"name":"Ferry.Game"}"#,
        );
        write(
            format!("{root}/Assets/Game/Ferry.cs"),
            "public class Ferry {}\n",
        );
        if self.git {
            git(&root, &["init", "-q"]);
            git(&root, &["config", "user.email", "t@t"]);
            git(&root, &["config", "user.name", "t"]);
            git(&root, &["config", "commit.gpgsign", "false"]);
            git(&root, &["add", "-A"]);
            git(&root, &["commit", "-qm", "baseline"]);
        }

        let db = Db::spawn().unwrap();
        let storage = open_storage(&db, &format!("{}/campaigns.db", dir.path()));
        let tasks = Rc::new(FakeTasks::default());
        let told: Rc<RefCell<Vec<String>>> = Rc::default();
        let runner_calls: Rc<RefCell<Vec<String>>> = Rc::default();
        let runner = suite_runner(&storage, &runner_calls, &self);
        let messenger: CampaignMessenger = {
            let told = told.clone();
            Rc::new(move |_, text| {
                told.borrow_mut().push(text.to_string_lossy());
                Box::pin(async { Ok(()) })
            })
        };
        let seed = Cell::new(0.0);
        let planner = Rc::new(Planner {
            ladder: self.ladder.to_vec(),
            seen: self.seen.clone(),
        });
        let mut built = bare_options(Surroundings {
            storage: storage.clone(),
            planner: super::tests_support::FakePlanner::probe(),
            task_manager: tasks.clone(),
            messenger,
            project_root: root.clone(),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
            env: [("HOME".to_owned(), dir.path().to_string())]
                .into_iter()
                .collect(),
            db,
            random: Rc::new(move || {
                seed.set((seed.get() + 0.137) % 1.0);
                seed.get()
            }),
        });
        built.planner = planner;
        built.scope_gate_mode = Some(self.mode);
        built.retry_adoption_grace_ms = Some(10.0);
        built.completed_settle_delay_ms = Some(0.0);
        built.max_milestone_attempts = Some(2.0);
        built.verify_compile = Some(Rc::new(|_, _| Box::pin(async { Ok(compiles()) })));
        built.acceptance_author = Some(self.author.clone());
        built.run_acceptance_suite = Some(runner);
        options(&mut built, &root);
        let manager = CampaignManager::new(built);
        manager.attach_events();
        Harness {
            manager,
            storage,
            root,
            tasks,
            told,
            runner_calls,
            author: self.author,
            edits: Cell::new(0),
            _dir: dir,
        }
    }
}

pub(super) fn compiles() -> CompileVerdict {
    CompileVerdict {
        ok: true,
        receipt: None,
        ran: true,
        errors: Some(0.0),
        detail: Some(js("compiles")),
        refused: None,
    }
}

fn label_of_test(storage: &CampaignStorage, test_name: &str) -> Option<String> {
    for campaign in storage.list_active().unwrap() {
        for stored in storage.list_acceptance(&campaign.id, None).unwrap() {
            let Some(test) = stored.file.tests.iter().find(|t| t.test_name == test_name) else {
                continue;
            };
            let row = campaign
                .requirements
                .as_ref()
                .and_then(|l| l.rows.iter().find(|r| r.rid == test.rid));
            return Some(
                row.and_then(|r| r.label.as_ref())
                    .map_or_else(|| test.rid.clone(), JsString::to_string_lossy),
            );
        }
    }
    None
}

/// The check files of the project that the editor would leave its assembly out for.
fn broken_files(root: &str, worker_broke: bool) -> Vec<String> {
    let folder = format!("{root}/{ACCEPTANCE_DIR}");
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };
    let mut broken: Vec<String> = entries
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.ends_with(".cs")
                && (std::fs::read_to_string(format!("{folder}/{name}"))
                    .unwrap()
                    .contains(DOES_NOT_COMPILE)
                    || (worker_broke && name.starts_with("Acceptance_")))
        })
        .collect();
    broken.sort();
    broken
}

fn write_record(root: &str, run_id: &str, filter: Option<&str>, names: usize, failed: &[&str]) {
    let quoted = |text: &str| sb_js::json::stringify(&Value::from(text)).unwrap();
    let result = if failed.is_empty() {
        "Passed"
    } else {
        "Failed"
    };
    let failed_names: Vec<String> = failed.iter().map(|n| quoted(n)).collect();
    write(
        format!("{root}/Recordings/tests/playmode-last.json"),
        format!(
            r#"{{"measuredAt":"{}","runId":{},"result":"{result}","total":{names},"passed":{},"failed":{},"skipped":0,"failedNames":[{}],"filter":{},"categories":null}}"#,
            iso_now(),
            quoted(run_id),
            names - failed.len(),
            failed.len(),
            failed_names.join(","),
            filter.map_or_else(|| "null".to_owned(), quoted),
        ),
    );
}

fn suite_runner(
    storage: &Rc<CampaignStorage>,
    calls: &Rc<RefCell<Vec<String>>>,
    build: &Build,
) -> AcceptanceSuiteRunner {
    let (storage, calls) = (storage.clone(), calls.clone());
    let (failing, worker_broke) = (build.failing.clone(), build.worker_broke.clone());
    let no_service = build.no_service;
    Rc::new(move |root, run_id, filter| {
        let asked = filter.test_filter.clone();
        let names: Vec<&str> = asked
            .as_deref()
            .unwrap_or("")
            .split(';')
            .filter(|n| !n.is_empty())
            .collect();
        calls.borrow_mut().push(asked.clone().unwrap_or_default());
        // A check file that does not compile: the editor leaves the whole acceptance assembly
        // out of the run, and says why in its output.
        let broken = broken_files(&root, worker_broke());
        let content = if !broken.is_empty() {
            write_record(&root, &run_id, asked.as_deref(), 0, &[]);
            let mut lines = vec![
                "PlayMode verification FAILED: no test executed, because the project does not compile — the test assembly was never built. Fix these first:".to_owned(),
            ];
            lines.extend(broken.iter().map(|f| {
                format!("  {ACCEPTANCE_DIR}/{f}(12,9): error CS0103: The name '{DOES_NOT_COMPILE}' does not exist in the current context")
            }));
            lines.join("\n")
        } else {
            let failed: Vec<&str> = names
                .iter()
                .copied()
                .filter(|n| failing(&label_of_test(&storage, n).unwrap_or_default()))
                .collect();
            write_record(&root, &run_id, asked.as_deref(), names.len(), &failed);
            if failed.is_empty() {
                "PlayMode verification passed".to_owned()
            } else {
                let mut lines = vec![
                    "PlayMode verification FAILED".to_owned(),
                    String::new(),
                    "Failed:".to_owned(),
                ];
                for name in failed {
                    let message = if no_service {
                        NO_SERVICE
                    } else {
                        "Expected: True  But was: False"
                    };
                    lines.push(format!("  {name}"));
                    lines.push(format!("      {message}"));
                }
                lines.join("\n")
            }
        };
        Box::pin(async move {
            Ok(SuiteAnswer {
                receipt: None,
                detail: None,
                content: Some(js(&content)),
            })
        })
    })
}

// ---------------------------------------------------------------- the worker

pub(super) fn integrity(
    keys: &[TerminalKey],
    infrastructure_errors: Option<f64>,
) -> TaskRunIntegrity {
    TaskRunIntegrity {
        run: RunIntegrity {
            terminal_keys: keys.to_vec(),
            worst: keys[0],
            source: RunIntegritySource::Spine,
            worker_models: vec![WORKER_MODEL.into()],
            nodes: None,
            unverified_nodes: None,
        },
        infrastructure_errors,
    }
}

/// `deriveTestVerdict` of one tool's output.
pub(super) fn verdict_of(tool: &str, content: &str) -> TaskTestVerdict {
    derive_test_verdict(&[TestEvidence {
        content: js(content),
        is_error: None,
        tool_name: Some(tool.to_owned()),
    }])
    .unwrap()
}

/// `opts` of `completeSprint`.
pub(super) struct Done {
    pub(super) integrity: TaskRunIntegrity,
    pub(super) verification: Option<TaskTestVerdict>,
    pub(super) result: String,
    pub(super) failed: bool,
    pub(super) error: Option<String>,
}

impl Default for Done {
    fn default() -> Self {
        Self {
            integrity: integrity(&[TerminalKey::Done], None),
            verification: None,
            result: "Sprint done: the ferry stops at lit piers.".into(),
            failed: false,
            error: None,
        }
    }
}

impl Done {
    pub(super) fn key(key: TerminalKey) -> Self {
        Self {
            integrity: integrity(&[key], None),
            ..Self::default()
        }
    }

    pub(super) fn verified(verification: &TaskTestVerdict) -> Self {
        Self {
            verification: Some(verification.clone()),
            ..Self::default()
        }
    }

    pub(super) fn said(result: String) -> Self {
        Self {
            result,
            ..Self::default()
        }
    }

    /// A task that ended `failed`, its result and error the same sentence.
    pub(super) fn failed(text: &str, key: TerminalKey) -> Self {
        Self {
            failed: true,
            error: Some(text.to_owned()),
            result: text.to_owned(),
            ..Self::key(key)
        }
    }
}

// ---------------------------------------------------------------- the harness

pub(super) struct Harness {
    pub(super) manager: Rc<CampaignManager>,
    pub(super) storage: Rc<CampaignStorage>,
    pub(super) root: String,
    pub(super) tasks: Rc<FakeTasks>,
    pub(super) told: Rc<RefCell<Vec<String>>>,
    pub(super) runner_calls: Rc<RefCell<Vec<String>>>,
    pub(super) author: Rc<Author>,
    edits: Cell<usize>,
    _dir: TempDir,
}

impl Harness {
    /// `start(h)`.
    pub(super) async fn start(&self) -> StoredCampaign {
        let ctx = CampaignContext {
            chat_id: "chat-1".into(),
            channel_type: "cli".into(),
            user_id: "owner-1".into(),
            conversation_id: None,
        };
        let started = self
            .manager
            .start_from_gdd(&ctx, &js(GDD), Some("docs/GDD.md"))
            .unwrap();
        let id = started.with(|c| c.id.clone());
        self.submitted(1).await;
        self.get(&id)
    }

    /// Stops the manager and waits for what its settles left running.
    pub(super) async fn end(self) {
        self.manager.dispose().unwrap().await;
    }

    pub(super) fn get(&self, id: &str) -> StoredCampaign {
        self.storage.get(id).unwrap().unwrap()
    }

    pub(super) fn change(&self, id: &str, change: impl FnOnce(&mut StoredCampaign)) {
        let mut stored = self.get(id);
        change(&mut stored);
        self.storage.save(&stored).unwrap();
    }

    pub(super) async fn until(&self, what: &str, holds: impl FnMut() -> bool) {
        wait_until(10.0, what, holds).await;
    }

    /// `expect(h.submitted).toHaveLength(count)`, waited for.
    pub(super) async fn submitted(&self, count: usize) {
        wait_until(10.0, &format!("{count} submits"), || {
            self.tasks.submitted() == count
        })
        .await;
    }

    pub(super) async fn at_milestone(&self, id: &str, index: f64) {
        wait_until(10.0, &format!("milestone {index}"), || {
            self.get(id).current_milestone == index
        })
        .await;
    }

    pub(super) async fn in_state(
        &self,
        id: &str,
        state: sb_acceptance::campaign::model::CampaignState,
    ) {
        wait_until(10.0, &format!("state {}", state.as_str()), || {
            self.get(id).state == state
        })
        .await;
    }

    pub(super) fn current_task(&self) -> String {
        let campaign = &self.storage.list_active().unwrap()[0];
        let milestone = &campaign.milestones[campaign.current_milestone as usize];
        milestone.evidence.task_id.clone().unwrap()
    }

    /// The worker's sprint: a real code change in the tree, then the task settles.
    pub(super) fn complete(&self, done: Done) -> String {
        let task_id = self.current_task();
        let edit = self.edits.get() + 1;
        self.edits.set(edit);
        write(
            format!("{}/Assets/Game/Edit{edit}.cs", self.root),
            format!("public class Edit{edit} {{}}\n"),
        );
        self.settle(&task_id, done);
        task_id
    }

    /// The task's row as the worker left it, then its event.
    pub(super) fn settle(&self, task_id: &str, done: Done) {
        let mut task = self.tasks.row(task_id).unwrap();
        task.status = if done.failed {
            TaskStatus::Failed
        } else {
            TaskStatus::Completed
        };
        task.updated_at = sb_rt::date_now();
        task.result = Some(js(&done.result));
        task.error = done.error.as_deref().map(js);
        let mut verification = done.verification.unwrap_or_else(|| TaskTestVerdict {
            detail: js("no test run observed"),
            ..TaskTestVerdict::default()
        });
        verification.run_integrity = Some(done.integrity);
        task.verification = Some(verification);
        self.tasks.give_row(task);
        if done.failed {
            let said = done.error.unwrap_or(done.result);
            self.tasks.emit("task:failed", task_id, &said);
        } else {
            self.tasks.emit("task:completed", task_id, &done.result);
        }
    }

    pub(super) fn git_log(&self) -> String {
        git(&self.root, &["log", "--format=%s"])
    }

    pub(super) fn head(&self) -> String {
        git(&self.root, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    pub(super) fn file(&self, id: &str, milestone: &str) -> AcceptanceSource {
        let stored = self.storage.list_acceptance(id, None).unwrap();
        stored
            .into_iter()
            .map(|s| s.file)
            .find(|f| f.milestone_id == milestone)
            .unwrap()
    }
}

// ---------------------------------------------------------------- reading the campaign

pub(super) fn by_label(campaign: &StoredCampaign, label: &str) -> RequirementRow {
    campaign
        .requirements
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .find(|r| r.label == Some(js(label)))
        .unwrap()
        .clone()
}

pub(super) fn verdict(milestone: &CampaignMilestone) -> &ScopeVerdictRecord {
    milestone.evidence.scope_verdict.as_ref().unwrap()
}

pub(super) fn reasons(milestone: &CampaignMilestone) -> &[GreenReason] {
    &verdict(milestone).reasons
}

pub(super) fn has_reason(milestone: &CampaignMilestone, code: GreenReasonCode, rid: &str) -> bool {
    reasons(milestone)
        .iter()
        .any(|r| r.code == code && r.rid.as_deref() == Some(rid))
}

pub(super) fn prompt(milestone: &CampaignMilestone) -> String {
    milestone.spec.prompt.to_string_lossy()
}

/// `(m.deliveryProofsMissing ?? []).join(" | ")`.
pub(super) fn proofs(milestone: &CampaignMilestone) -> String {
    let proofs = milestone.evidence.delivery_proofs_missing.as_deref();
    proofs
        .unwrap_or_default()
        .iter()
        .map(JsString::to_string_lossy)
        .collect::<Vec<_>>()
        .join(" | ")
}

pub(super) fn last_error(campaign: &StoredCampaign) -> String {
    campaign
        .last_error
        .as_ref()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

/// `expect(text).toMatch(/pattern/)`.
pub(super) fn matches(text: &str, pattern: &str) -> bool {
    sb_js::Regex::new(pattern, "").unwrap().test(text).unwrap()
}

/// The full name of a row's current or first system test.
pub(super) fn test_name_of(row: &RequirementRow) -> String {
    row.checks
        .iter()
        .find_map(|c| match c {
            AcceptanceCheckRef::Test { test_name, .. } => Some(test_name.clone()),
            _ => None,
        })
        .unwrap_or_default()
}
