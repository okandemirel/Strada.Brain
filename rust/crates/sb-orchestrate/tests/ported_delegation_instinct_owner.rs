//! `agents/multi/delegation/delegation-instinct-owner.test.ts` (#60): a delegated run is given its
//! caller's own learning, and nobody else's. A real root run for a person calls the real
//! delegation tool; the delegate's setup asks the real retriever over the real learning store.
//!
//! The original watches `createMemoryRefresher` for the identity the delegate's in-run refresher
//! is made with. That is out of reach here, so the case gives the delegate re-retrieval, teaches
//! rules while it runs and reads which of them a later retrieval counted as a cross-session hit:
//! the caller's and nobody else's.
#![allow(clippy::unwrap_used)]

mod delt1_runs;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use delt1_runs::learning::{seed, seed_from_boot, storage};
use delt1_runs::{
    Model, Rig, Say, Setup, Tool, background_run, factory, read_only, request, root_orchestrator,
    run, types,
};
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::ScopeFilterMode;
use sb_contracts::learning::types::{DEFAULT_LEARNING_CONFIG, InstinctType};
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::learning::hooks::error_learning_hooks::ErrorLearningHooks;
use sb_learning::learning::matching::pattern_matcher::{
    PatternMatcher, PatternMatcherOptions, ScopeContext,
};
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::scoring::confidence_scorer::{ConfidenceScorer, ConfidenceScorerConfig};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_orchestrate::agents::multi::delegation::delegation_manager::DelegationManager;
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, DelegationTool,
};
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;

const ROOT_TASK: &str = "Survey the harbour weather stations";
/// What every seeded instinct is triggered by; both delegated tasks say it.
const TRIGGER: &str = "calibrate the anemometer against the reference mast";
const DELEGATED_TASK: &str =
    "calibrate the anemometer against the reference mast at the north station";
const NESTED_TASK: &str =
    "calibrate the anemometer against the reference mast at the south station";
const PROJECT: &str = "harbour-stations";

const ALICE_RULE: &str = "Alice wants every anemometer calibration logged in knots.";
const BOB_RULE: &str = "Bob wants every anemometer calibration logged in metres per second.";
const PROJECT_RULE: &str = "Anemometer calibration needs the reference mast reading first.";
/// Learning filed under the delegate's own id: the caller's person is not "sub-agent".
const SUB_AGENT_RULE: &str =
    "Sub-agents log every anemometer calibration in furlongs per fortnight.";
const READ_ERROR: &str =
    "Assets/Station.cs(1,1): CS0006 — Metadata file 'Harbour.Mast.dll' could not be found";
const ALICE_FIX: &str = "Alice: rebuild the mast library before reading again.";
const BOB_FIX: &str = "Bob: restart the station logger before reading again.";

type During = Rc<dyn Fn(ToolContext)>;

struct Case {
    rig: Rig,
    model: Rc<Model>,
    /// How many tool calls a delegated run makes.
    rounds: Rc<Cell<usize>>,
    root_planned: Rc<Cell<bool>>,
    learning: LearningStorage,
    /// What each `anemometer_read` call was handed, in call order.
    contexts: Rc<RefCell<Vec<ToolContext>>>,
    /// The delegate's tool starts one more delegation with its own context.
    nest: Rc<RefCell<Option<Rc<DelegationManager>>>>,
    /// What a case does while the delegate's tool runs.
    during: Rc<RefCell<Option<During>>>,
    fail_read: Rc<Cell<bool>>,
}

impl Case {
    fn new() -> Self {
        let rig = Rig::new(PROJECT);
        let root_planned = Rc::new(Cell::new(false));
        let planned = root_planned.clone();
        let rounds: Rc<Cell<usize>> = Rc::new(Cell::new(1));
        let wanted = rounds.clone();
        let model = Model::new(move |call, _| {
            let made = call
                .messages
                .iter()
                .filter(|m| m.role() == "assistant")
                .count();
            if call.called_a_tool()
                && (call.first_turn().starts_with(ROOT_TASK) || made >= wanted.get())
            {
                return Say::Text("Done.");
            }
            let root = call.first_turn().starts_with(ROOT_TASK);
            if root && call.planning() {
                planned.set(true);
                return Say::Text(
                    "1. Delegate the north anemometer calibration to a station check.",
                );
            }
            if root {
                Say::Tool(
                    "delegate_station_check",
                    format!(r#"{{"task":"{DELEGATED_TASK}"}}"#),
                )
            } else {
                Say::Tool("anemometer_read", r#"{"station":"north"}"#.to_owned())
            }
        });
        let learning = storage(&rig);
        let case = Case {
            rig,
            model,
            rounds,
            root_planned,
            learning,
            contexts: Rc::default(),
            nest: Rc::default(),
            during: Rc::default(),
            fail_read: Rc::default(),
        };
        case.rule("inst-alice", ALICE_RULE, "user", Some("alice"));
        case.rule("inst-bob", BOB_RULE, "user", Some("bob"));
        case.rule("inst-project", PROJECT_RULE, "project", None);
        case.rule("inst-sub-agent", SUB_AGENT_RULE, "user", Some("sub-agent"));
        case
    }

    fn rule(&self, id: &str, action: &str, scope: &str, user: Option<&str>) {
        let project = self.rig.path(PROJECT);
        seed(
            &self.learning,
            id,
            InstinctType::UserTeaching,
            TRIGGER,
            action,
            Some((&project, scope, user)),
        );
    }

    fn anemometer(&self) -> Rc<dyn ITool> {
        let (contexts, nest, during, fail) = (
            self.contexts.clone(),
            self.nest.clone(),
            self.during.clone(),
            self.fail_read.clone(),
        );
        Tool::new(
            "anemometer_read",
            "Read a harbour station's anemometer.",
            r#"{"type":"object","properties":{"station":{"type":"string"}}}"#,
            move |_, context| {
                contexts.borrow_mut().push(context.clone());
                let once = during.borrow_mut().take();
                if let Some(during) = once {
                    during(context.clone());
                }
                let nest = nest.borrow_mut().take();
                let failed = fail.get();
                Box::pin(async move {
                    if let Some(manager) = nest {
                        let mut nested = request("station_check", NESTED_TASK);
                        nested.parent_agent_id = "delegate-agent".to_owned();
                        nested.depth = 1.0;
                        nested.tool_context = context;
                        manager.delegate(nested).await.unwrap();
                    }
                    if failed {
                        (READ_ERROR.to_owned(), true)
                    } else {
                        ("north: 12 knots".to_owned(), false)
                    }
                })
            },
        )
    }

    fn matcher(&self) -> PatternMatcher {
        PatternMatcher::new(self.learning.clone(), PatternMatcherOptions::default())
    }

    /// The retriever of a case, scoped as bootstrap scopes it at boot.
    fn retriever(&self, session: Option<&str>, boot: Option<f64>) -> Rc<InstinctRetriever> {
        Rc::new(InstinctRetriever::new(
            self.matcher(),
            InstinctRetrieverOptions {
                scope_context: Some(ScopeContext {
                    project_path: self.rig.path(PROJECT),
                    scope_filter: ScopeFilterMode::ProjectAndUniversal,
                    user_id: None,
                    max_age_days: None,
                    recency_boost: 1.0,
                    scope_boost: 1.1,
                    current_boot_count: boot,
                    current_session_id: session.map(str::to_owned),
                }),
                storage: Some(self.learning.clone()),
                ..InstinctRetrieverOptions::default()
            },
        ))
    }

    fn shared(&self, error_learning: bool) -> SharedOrchestratorDeps {
        let mut shared = delt1_runs::hooks_off();
        shared.instinct_retriever = Some(self.retriever(None, None));
        if error_learning {
            let pipeline = LearningPipeline::new(
                self.learning.clone(),
                DEFAULT_LEARNING_CONFIG.clone(),
                None,
                None,
                None,
            )
            .unwrap();
            shared.error_learning_hooks = Some(Rc::new(ErrorLearningHooks::new(
                pipeline,
                self.matcher(),
                ConfidenceScorer::new(ConfidenceScorerConfig::default()),
                self.learning.clone(),
            )));
        }
        shared
    }

    fn setup(&self, shared: SharedOrchestratorDeps) -> Setup {
        let mut setup = self.rig.setup(PROJECT, &self.model);
        setup.types = types("station_check", 10.0);
        setup.parent_tools = vec![self.anemometer()];
        setup.metadata = Rc::new(RefCell::new(read_only(&["anemometer_read"])));
        setup.shared = shared;
        setup
    }

    /// A root background run for `user` whose one tool delegates to `manager`.
    async fn run_root(
        &self,
        user: &str,
        manager: Rc<DelegationManager>,
        shared: SharedOrchestratorDeps,
    ) {
        let tool: Rc<dyn ITool> = Rc::new(DelegationTool::new(
            types("station_check", 10.0).remove(0),
            manager,
            DelegationParent::Id("root-agent".to_owned()),
            0.0,
        ));
        let root = root_orchestrator(
            &self.model,
            &self.rig.path(PROJECT),
            vec![tool],
            Default::default(),
            &shared,
        );
        background_run(root, ROOT_TASK, "harbour-chat", user).await;
        // The path a real run takes: plan, then delegate from the executing turn.
        assert!(self.root_planned.get(), "the root run never planned");
    }

    /// The system prompts of the model calls of the run whose first turn names `task`.
    fn prompts_of_run(&self, task: &str) -> Vec<String> {
        let named = format!("Task: {task}");
        let prompts: Vec<String> = self
            .model
            .calls
            .borrow()
            .iter()
            .filter(|call| call.first_turn().contains(&named))
            .map(|call| call.system.clone())
            .collect();
        assert!(
            !prompts.is_empty(),
            "no model call belongs to the run for {task:?}"
        );
        prompts
    }

    fn instinct_users(&self) -> Vec<Option<String>> {
        self.contexts
            .borrow()
            .iter()
            .map(|c| c.parent_run.as_ref().unwrap().instinct_user_id())
            .collect()
    }
}

#[test]
fn gives_the_delegate_its_callers_own_user_scoped_instinct_and_never_another_users() {
    run(async || {
        let case = Case::new();
        let manager = case.rig.manager(case.setup(case.shared(false)));
        case.run_root("alice", manager, case.shared(false)).await;

        let delegated = case.prompts_of_run(DELEGATED_TASK).remove(0);
        assert!(
            delegated.contains(ALICE_RULE),
            "alice's own learning did not reach her delegate"
        );
        assert!(
            !delegated.contains(BOB_RULE),
            "another user's private learning reached the delegate"
        );
        assert!(
            delegated.contains(PROJECT_RULE),
            "shared project learning is still given"
        );
        assert!(
            !delegated.contains(SUB_AGENT_RULE),
            "the delegate was given learning filed under its own id"
        );
    });
}

#[test]
fn keeps_everything_else_keyed_by_the_sub_agent_only_instinct_retrieval_changes_identity() {
    run(async || {
        let case = Case::new();
        let manager = case.rig.manager(case.setup(case.shared(false)));
        case.run_root("alice", manager, case.shared(false)).await;

        assert_eq!(case.instinct_users(), [Some("alice".to_owned())]);
        // Memory recall and the autonomy-pref key stay the delegate's own.
        let contexts = case.contexts.borrow();
        assert_eq!(contexts[0].recall_user_id.as_deref(), Some("sub-agent"));
        assert_eq!(contexts[0].user_id, None);
    });
}

#[test]
fn hands_the_delegates_in_run_refresher_the_same_owner_its_setup_retrieved_for() {
    run(async || {
        let case = Case::new();
        // The refresher recalls between the delegate's tool rounds.
        case.rounds.set(4);
        let mut shared = case.shared(false);
        // A retrieval of a rule from an earlier boot counts a hit on it.
        shared.instinct_retriever = Some(case.retriever(Some("session-now"), Some(2.0)));
        let mut setup = case.setup(shared);
        setup.factory = factory(&case.model, |options| {
            options.re_retrieval_config = Some(ReRetrievalConfig {
                enabled: true,
                interval: 1.0,
                topic_shift_enabled: false,
                topic_shift_threshold: 0.4,
                max_re_retrievals: 10.0,
                timeout_ms: 5000.0,
                memory_limit: 3.0,
                rag_top_k: 6.0,
            });
        });
        let manager = case.rig.manager(setup);
        let (learning, project) = (case.learning.clone(), case.rig.path(PROJECT));
        *case.during.borrow_mut() = Some(Rc::new(move |_| {
            for (id, user) in [("inst-alice-late", "alice"), ("inst-bob-late", "bob")] {
                seed_from_boot(
                    &learning,
                    id,
                    InstinctType::UserTeaching,
                    TRIGGER,
                    &format!("A rule {user} taught while the delegate ran."),
                    Some((&project, "user", Some(user))),
                    Some(1.0),
                );
            }
        }));
        case.run_root("alice", manager, case.shared(false)).await;

        let hits = |id: &str| {
            let found = case.learning.get_instinct(id).unwrap().unwrap();
            found.cross_session_hit_count.unwrap_or(0.0)
        };
        assert_eq!(
            hits("inst-alice-late"),
            1.0,
            "the refresher did not recall for alice"
        );
        assert_eq!(
            hits("inst-bob-late"),
            0.0,
            "the refresher recalled another user's rule"
        );
    });
}

#[test]
fn carries_the_callers_person_through_a_delegates_own_delegation() {
    run(async || {
        let case = Case::new();
        let manager = case.rig.manager(case.setup(case.shared(false)));
        // The manager is the one the root run delegates through.
        *case.nest.borrow_mut() = Some(manager.clone());
        case.run_root("bob", manager, case.shared(false)).await;

        let nested = case.prompts_of_run(NESTED_TASK).remove(0);
        assert!(
            nested.contains(BOB_RULE),
            "bob's learning did not reach his delegate's delegate"
        );
        assert!(
            !nested.contains(ALICE_RULE),
            "another user's private learning reached the nested delegate"
        );
        assert!(!nested.contains(SUB_AGENT_RULE));
        assert_eq!(
            case.instinct_users(),
            [Some("bob".to_owned()), Some("bob".to_owned())]
        );
    });
}

#[test]
fn a_delegation_with_no_calling_run_gets_shared_learning_only_as_before() {
    run(async || {
        let case = Case::new();
        let manager = case.rig.manager(case.setup(case.shared(false)));
        let project = case.rig.path(PROJECT);
        let mut asked = request("station_check", DELEGATED_TASK);
        asked.parent_agent_id = "root-agent".to_owned();
        asked.tool_context = ToolContext {
            project_path: project.clone(),
            working_directory: project,
            read_only: false,
            ..ToolContext::default()
        };
        manager.delegate(asked).await.unwrap();

        let delegated = case.prompts_of_run(DELEGATED_TASK).remove(0);
        assert!(delegated.contains(PROJECT_RULE));
        for private in [ALICE_RULE, BOB_RULE, SUB_AGENT_RULE] {
            assert!(
                !delegated.contains(private),
                "a private instinct reached a delegate whose caller is unknown"
            );
        }
    });
}

#[test]
fn chooses_the_delegates_recovery_guidance_for_its_callers_person_never_another_users() {
    run(async || {
        let case = Case::new();
        let project = case.rig.path(PROJECT);
        for (id, action, user) in [
            ("fix-alice", ALICE_FIX, "alice"),
            ("fix-bob", BOB_FIX, "bob"),
        ] {
            seed(
                &case.learning,
                id,
                InstinctType::ErrorFix,
                READ_ERROR,
                action,
                Some((&project, "user", Some(user))),
            );
        }
        case.fail_read.set(true);
        let manager = case.rig.manager(case.setup(case.shared(true)));
        case.run_root("alice", manager, case.shared(true)).await;

        assert_eq!(
            case.contexts.borrow().len(),
            1,
            "the delegate never read the anemometer"
        );
        // Recovery guidance is recorded as shown only when it reached the prompt.
        case.learning.flush().unwrap();
        let (db, handle) = case.learning.get_database().unwrap();
        let shown: Vec<String> = db
            .with(&handle, |c| {
                sb_sqlite::all(c, "SELECT instinct_id FROM instinct_exposure_log", &[])
            })
            .unwrap()
            .into_iter()
            .map(|row| {
                row.get("instinct_id")
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string_lossy()
            })
            .collect();
        assert!(
            shown.iter().any(|id| id == "fix-alice"),
            "alice's own recovery rule was not offered to her delegate"
        );
        assert!(
            !shown.iter().any(|id| id == "fix-bob"),
            "another user's private recovery rule was offered"
        );
    });
}
