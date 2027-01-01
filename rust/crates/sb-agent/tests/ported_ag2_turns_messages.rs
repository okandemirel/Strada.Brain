//! Whole messages through `handle_message`: `goal-tree-discard.test.ts`, the install prompts of
//! `orchestrator-deps-setup.test.ts`, `orchestrator-teaching-scope.test.ts`, the image task of
//! `orchestrator-session-manager.task-turn.live.test.ts`, and the cases other units left for the
//! shell's message path.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;

use ag2_turns_support::{
    Chan, Model, Script, call, calls_reply, health, incoming, js, json_of, object, options, queued,
    say, text_reply,
};
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType, ChannelType};
use sb_contracts::goals::types::{
    GoalNode, GoalNodes, GoalStatus, GoalTree, generate_goal_node_id,
};
use sb_contracts::learning::types::{DEFAULT_LEARNING_CONFIG, InstinctType};
use sb_engine::agent_core::engine::tool_turn::history::tool_turn_message;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::storage::learning_storage::{InstinctFilter, LearningStorage};
use sb_replay::TempDir;
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_turn::agents::orchestrator_loop_shared::{
    ExecuteAndTrackToolsParams, execute_and_track_tools,
};
use sb_turn::agents::orchestrator_loop_utils::build_tool_result_content_blocks;
use sb_values::agents::autonomy::terminal_outcome::is_failed_terminal_key;

/// The originals' logger keeps errors only, and the verifier reads what it keeps: a warning of
/// this run in the ring would send the finished answer back.
fn run<T: Clone + 'static>(test: impl Future<Output = T> + 'static) -> T {
    static LOG: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = LOG.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("error", &format!("{}/errors.log", dir.path())).unwrap();
    ag2_turns_support::run(test)
}

struct Built {
    orch: Rc<Orchestrator>,
    channel: Rc<Chan>,
    model: Rc<Model>,
    project: TempDir,
}

fn build(change: impl FnOnce(&mut OrchestratorOptions)) -> Built {
    let model = Model::new(queued(Vec::new(), None));
    let channel: Rc<Chan> = Rc::default();
    let project = TempDir::new().unwrap();
    let mut opts = options(&model, Vec::new(), &channel, &project.path());
    change(&mut opts);
    Built {
        orch: Orchestrator::new(opts).unwrap(),
        channel,
        model,
        project,
    }
}

// --------------------------------------------------------------- interrupted goal trees

fn interrupted_tree(task: &str) -> GoalTree {
    let root = generate_goal_node_id().unwrap();
    let child = generate_goal_node_id().unwrap();
    let now = sb_rt::date_now();
    let node = |id: &str, parent: Option<&str>, task: &str, depth: f64| GoalNode {
        id: id.into(),
        parent_id: parent.map(Into::into),
        task: js(task),
        depends_on: parent.map(Into::into).into_iter().collect(),
        depth,
        status: GoalStatus::Executing,
        result: None,
        error: None,
        created_at: now,
        updated_at: now,
        started_at: (depth > 0.0).then_some(now),
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    };
    let mut nodes = GoalNodes::new();
    nodes.set(root.clone(), node(&root, None, "Build the board", 0.0));
    nodes.set(
        child.clone(),
        node(&child, Some(&root), "Wire the input", 1.0),
    );
    GoalTree {
        root_id: root,
        session_id: "chat1".to_owned(),
        task_description: js(task),
        nodes,
        created_at: now,
        plan_summary: None,
    }
}

struct Goals {
    built: Built,
    storage: Rc<GoalStorage>,
    trees: Vec<GoalTree>,
    _dir: TempDir,
}

/// An orchestrator holding the trees a boot found interrupted: one, or two.
fn goals(count: usize) -> Goals {
    let dir = TempDir::new().unwrap();
    let mut storage = GoalStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        format!("{}/goals.db", dir.path()),
    )
    .with_strada_home(dir.path());
    storage.initialize().unwrap();
    let trees: Vec<GoalTree> = ["Build the board", "Score the match"][..count]
        .iter()
        .map(|task| interrupted_tree(task))
        .collect();
    for tree in &trees {
        storage.upsert_tree(tree, Some("executing")).unwrap();
    }
    assert_eq!(storage.get_interrupted_trees().unwrap().len(), count);
    let found = if count == 1 {
        storage.get_interrupted_trees().unwrap()
    } else {
        trees.clone()
    };
    let built = build(|o| o.interrupted_goal_trees = found);
    let storage = Rc::new(storage);
    built.orch.set_goal_storage(storage.clone());
    Goals {
        built,
        storage,
        trees,
        _dir: dir,
    }
}

async fn tell(g: &Goals, text: &str) {
    g.built
        .orch
        .handle_message(incoming(ChannelType::Cli, "chat1", None, "user1", text))
        .await
        .unwrap();
}

fn sent(g: &Goals) -> Vec<String> {
    g.built.channel.to("chat1")
}

/// The stored statuses of a tree's nodes, in order.
fn statuses(g: &Goals, tree: usize) -> Vec<&'static str> {
    g.storage
        .get_tree(&g.trees[tree].root_id)
        .unwrap()
        .expect("the tree is gone")
        .nodes
        .iter()
        .map(|(_, node)| node.status.as_str())
        .collect()
}

fn stored(g: &Goals, tree: usize) -> bool {
    g.storage
        .get_tree(&g.trees[tree].root_id)
        .unwrap()
        .is_some()
}

#[test]
fn removes_the_tree_from_goal_storage_so_it_is_not_detected_again() {
    run(async {
        let g = goals(1);
        tell(&g, "discard").await;
        assert!(
            g.storage.get_interrupted_trees().unwrap().is_empty(),
            "the tree is still 'executing' in goals.db"
        );
        assert!(!stored(&g, 0));
    });
}

#[test]
fn says_how_many_trees_were_removed() {
    run(async {
        let g = goals(1);
        tell(&g, "discard").await;
        assert!(
            sent(&g)
                .iter()
                .any(|m| m.to_lowercase().contains("discarded") && m.contains("1 ")),
            "{:?}",
            sent(&g)
        );
    });
}

#[test]
fn persists_the_reset_so_a_crash_mid_resume_does_not_re_resume_stale_rows() {
    run(async {
        let g = goals(1);
        tell(&g, "resume").await;
        assert_eq!(statuses(&g, 0), ["pending", "pending"]);
    });
}

#[test]
fn keeps_the_offer_alive_and_the_person_is_told_once() {
    run(async {
        let g = goals(1);
        tell(&g, "what is the status?").await;
        let offered = sent(&g)
            .iter()
            .filter(|m| m.to_lowercase().contains("interrupted goal tree"))
            .count();
        assert!(offered >= 1, "{:?}", sent(&g));
        tell(&g, "and now?").await;
        let told = sent(&g)
            .iter()
            .filter(|m| {
                let m = m.to_lowercase();
                m.contains("stays on offer") || m.contains("stay on offer")
            })
            .count();
        assert_eq!(told, 1, "{:?}", sent(&g));
        tell(&g, "resume").await;
        assert_eq!(statuses(&g, 0), ["pending", "pending"]);
    });
}

#[test]
fn takes_resume_with_a_full_stop_as_resume() {
    run(async {
        let g = goals(1);
        tell(&g, "Resume.").await;
        assert_eq!(statuses(&g, 0), ["pending", "pending"]);
    });
}

#[test]
fn resumes_that_tree_only_without_a_model_turn_and_keeps_the_other_on_offer() {
    run(async {
        let g = goals(2);
        tell(&g, "Resume #2").await;
        assert_eq!(statuses(&g, 1), ["pending", "pending"]);
        assert!(
            statuses(&g, 0).contains(&"executing"),
            "tree #1 was resumed too"
        );
        assert_eq!(g.built.model.calls(), 0);

        // The first tree is still waiting for an answer: discarding now removes it alone.
        tell(&g, "discard").await;
        assert!(!stored(&g, 0));
        assert!(stored(&g, 1));
    });
}

#[test]
fn a_number_that_is_not_on_offer_resumes_nothing_and_says_so() {
    run(async {
        let g = goals(2);
        tell(&g, "resume #3").await;
        assert!(statuses(&g, 0).contains(&"executing"));
        assert!(statuses(&g, 1).contains(&"executing"));
        assert_eq!(g.built.model.calls(), 0);
        assert!(
            sent(&g)
                .iter()
                .any(|m| m.contains("#3") && (m.contains("1 to 2") || m.contains("1 and 2"))),
            "{:?}",
            sent(&g)
        );
        tell(&g, "resume #1").await;
        assert_eq!(statuses(&g, 0), ["pending", "pending"]);
    });
}

// ----------------------------------------------------------- dependency install prompts

/// A `git` that records what it was asked and adds the submodule it is told to; while `hold`
/// stands it does not answer. The orchestrator finds it as the only thing on its `PATH`.
struct Git {
    dir: TempDir,
}

impl Git {
    #[cfg(windows)]
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let source = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ag2_turns_support/fake_git.rs"
        );
        let built = std::process::Command::new("rustc")
            .args(["--edition", "2021", source, "-o"])
            .arg(format!("{}/git.exe", dir.path()))
            .status()
            .unwrap();
        assert!(built.success());
        Self { dir }
    }

    #[cfg(unix)]
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let at = dir.path();
        let script = format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\nprintf '%s\\n' \"$*\" >> '{at}/asked'\n\
             case \"$1\" in\n\
             rev-parse) pwd ;;\n\
             submodule)\n  while [ -e '{at}/hold' ]; do sleep 0.01; done\n  \
             for p in \"$4\" Packages/Submodules/Strada.Modules; do\n  \
             mkdir -p \"$p\" && echo '{{}}' > \"$p/package.json\"\n  done ;;\n\
             esac\n"
        );
        let path = format!("{at}/git");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir }
    }

    fn installs(&self) -> Vec<String> {
        std::fs::read_to_string(format!("{}/asked", self.dir.path()))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with("submodule add"))
            .map(str::to_owned)
            .collect()
    }
}

fn deps_build(git: &Git) -> Built {
    let mut env = sb_log::runtime_paths::Env::new();
    env.insert("PATH".to_owned(), git.dir.path());
    build(|o| {
        o.env = Some(Rc::new(env));
        o.strada_deps = Some(StradaDepsStatus::default());
    })
}

async fn told(orch: &Rc<Orchestrator>, user: &str, text: &str) {
    say(orch, "chat-1", user, text).await;
}

#[test]
fn yesterday_does_not_install() {
    run(async {
        let git = Git::new();
        let built = deps_build(&git);
        told(&built.orch, "alice", "hello").await;
        told(&built.orch, "alice", "I did this yesterday already").await;
        assert!(git.installs().is_empty());
    });
}

#[test]
fn a_real_yes_from_the_person_who_was_asked_installs() {
    run(async {
        let git = Git::new();
        let built = deps_build(&git);
        told(&built.orch, "alice", "hello").await;
        told(&built.orch, "alice", "yes").await;
        // The project, the core package and no config override: its own repository, its path.
        let installs = git.installs();
        assert_eq!(installs.len(), 1, "{installs:?}");
        assert!(installs[0].contains("Strada.Core"), "{installs:?}");
        assert!(installs[0].ends_with("Packages/Submodules/Strada.Core"));
        assert!(
            std::path::Path::new(&format!(
                "{}/Packages/Submodules/Strada.Core/package.json",
                built.project.path()
            ))
            .exists()
        );
    });
}

#[test]
fn another_member_of_the_chat_cannot_answer_the_prompt_someone_else_was_shown() {
    run(async {
        let git = Git::new();
        let built = deps_build(&git);
        told(&built.orch, "alice", "hello").await;
        told(&built.orch, "mallory", "yes").await;
        assert!(git.installs().is_empty());
    });
}

#[test]
fn a_message_sent_during_the_install_waits_for_it_instead_of_answering_again() {
    run(async {
        let git = Git::new();
        let built = deps_build(&git);
        told(&built.orch, "alice", "hello").await;
        let hold = format!("{}/hold", git.dir.path());
        std::fs::write(&hold, "").unwrap();

        let say = |text: &str| {
            let message = incoming(ChannelType::Cli, "chat-1", None, "alice", text);
            let orch = built.orch.clone();
            sb_rt::start(async move {
                orch.handle_message(message)
                    .await
                    .map_err(|e| e.to_string())
            })
        };
        let first = say("yes");
        let second = say("yes, and then add a player controller");
        while git.installs().is_empty() {
            sb_rt::sleep(5.0).await;
        }
        sb_rt::sleep(20.0).await;
        std::fs::remove_file(&hold).unwrap();
        first.await.unwrap();
        second.await.unwrap();
        assert_eq!(git.installs().len(), 1, "{:?}", git.installs());
    });
}

// ------------------------------------------------------------- who may teach everyone

const TEACHING: &str = "remember: in this project always run the deploy script before building";

struct Identities;

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        Ok(Some("owner-1".to_owned()))
    }
    fn has(&self, id: &str) -> Result<bool, AppError> {
        Ok(id == "owner-1" || id == "mallory")
    }
    fn count(&self) -> Result<f64, AppError> {
        Ok(2.0)
    }
}

struct Learning {
    built: Built,
    storage: LearningStorage,
    pipeline: Rc<LearningPipeline>,
    db: sb_sqlite::Db,
    dir: TempDir,
}

fn learning() -> Learning {
    let dir = TempDir::new().unwrap();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = LearningStorage::new(db.clone(), format!("{}/learning.db", dir.path()));
    storage.initialize().unwrap();
    let mut config = DEFAULT_LEARNING_CONFIG.clone();
    config.enabled = true;
    config.min_confidence_for_creation = 0.5;
    config.batch_size = 5.0;
    let pipeline =
        Rc::new(LearningPipeline::new(storage.clone(), config, None, None, None).unwrap());
    pipeline.set_project_path("/tmp/test-project");
    let held = pipeline.clone();
    let built = build(|o| o.learning_pipeline = Some(held));
    Learning {
        built,
        storage,
        pipeline,
        db,
        dir,
    }
}

/// The feedback rows of one kind: user, scope, source, content.
fn feedback(l: &Learning, kind: &'static str) -> Vec<[String; 4]> {
    let handle =
        l.db.open_existing(&format!("{}/learning.db", l.dir.path()), true)
            .unwrap();
    l.db.with(&handle, move |c| {
        sb_sqlite::all(
            c,
            &format!(
                "SELECT user_id, scope_type, source, content FROM feedback WHERE type = '{kind}'"
            ),
            &[],
        )
    })
    .unwrap()
    .iter()
    .map(|row| {
        ["user_id", "scope_type", "source", "content"].map(|key| {
            row.get(key)
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        })
    })
    .collect()
}

/// The one teaching a message left, as `(scope, user)`: what `teachExplicit` stored.
async fn teach(user: &str) -> (String, String) {
    set_instance_identity_store(Some(Rc::new(Identities)));
    let l = learning();
    l.built
        .orch
        .handle_message(incoming(
            ChannelType::Web,
            &format!("chat-{user}"),
            None,
            user,
            TEACHING,
        ))
        .await
        .unwrap();
    let taught: Vec<_> = l
        .storage
        .get_instincts(&InstinctFilter::default())
        .unwrap()
        .into_iter()
        .filter(|i| i.r#type == InstinctType::UserTeaching)
        .collect();
    set_instance_identity_store(None);
    l.pipeline.stop();
    assert_eq!(taught.len(), 1, "the teaching never reached the pipeline");
    let scope = taught[0]
        .scope_type
        .as_ref()
        .map(|s| s.as_str().to_owned())
        .unwrap_or_default();
    (scope, taught[0].user_id.clone().unwrap_or_default())
}

#[test]
fn keeps_a_guests_in_this_project_teaching_user_scoped_and_theirs() {
    run(async {
        assert_eq!(teach("mallory").await, ("user".into(), "mallory".into()));
    });
}

#[test]
fn lets_the_instance_owner_teach_a_project_rule() {
    run(async {
        assert_eq!(teach("owner-1").await.0, "project");
    });
}

// --------------------------------------------------- a correction of the agent's turn

/// The corrections a follow-up to an agent turn left.
async fn corrections(follow_up: &str) -> Vec<[String; 4]> {
    let l = learning();
    say(&l.built.orch, "chat-c", "u1", "write the valve scheduler").await;
    assert!(feedback(&l, "correction").is_empty());
    say(&l.built.orch, "chat-c", "u1", follow_up).await;
    let rows = feedback(&l, "correction");
    l.pipeline.stop();
    rows
}

#[test]
fn the_orchestrators_message_path_consults_the_detector() {
    run(async {
        assert_eq!(corrections("no, use UnityEvent instead").await.len(), 1);
        assert!(corrections("thanks, that works").await.is_empty());
    });
}

#[test]
fn a_detected_correction_is_routed_into_the_learning_pipeline() {
    run(async {
        let rows = corrections("no, use UnityEvent instead").await;
        let [user, _, source, content] = &rows[0];
        assert_eq!(user, "u1");
        assert_eq!(source, "natural_language");
        assert_eq!(
            content,
            "original: Hello! | corrected: no, use UnityEvent instead"
        );
    });
}

// ------------------------------------------------------------------- the quota notice

#[test]
fn is_what_a_failed_terminal_actually_consults() {
    run(async {
        const REFUSAL: &str = "You've reached your usage limit for this billing cycle.";
        let health = health();
        let held = health.clone();
        let built = build(|o| o.provider_health = held);
        let key = || {
            built
                .orch
                .terminal_message_for_tests(None, Some(TerminalStatus::Failed))
                .map(|k| format!("{k:?}"))
        };
        assert_eq!(key().as_deref(), Some("ProviderAbort"));
        health.record_quota_exhausted("mock", REFUSAL);
        assert_eq!(key().as_deref(), Some("ProviderQuota"));
    });
}

#[test]
fn a_background_run_stopped_by_the_cost_cap_reports_the_spending_limit_too() {
    run(async {
        let built = build(|_| {});
        let key = built
            .orch
            .terminal_message_for_tests(Some("budget-exhausted:cost"), Some(TerminalStatus::Failed))
            .unwrap();
        assert_eq!(format!("{key:?}"), "CostBudgetExceeded");
        assert!(is_failed_terminal_key(Some(key.as_str())));
    });
}

// ---------------------------------------- the image task through a 60-call tool loop

const TOOL_CALLS: usize = 60;
const OLD_QUESTION: &str = "old question: which jetty does the morning ferry leave from?";
const TASK_TEXT: &str = "Compare the attached ferry timetable photo against the bakery delivery slots and list the clashes.";

/// A read-only lookup that answers with a short, distinct line per call.
struct SlotLookup;

#[async_trait::async_trait(?Send)]
impl IToolBase for SlotLookup {
    fn name(&self) -> String {
        "slot_lookup".to_owned()
    }
    fn description(&self) -> String {
        "Look up one delivery slot in the bakery timetable (read-only).".to_owned()
    }
    fn input_schema(&self) -> Object {
        object(&[("type", "object")]).as_object().unwrap().clone()
    }
    async fn execute(
        &self,
        input: Object,
        _: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let slot = match input.get("slot") {
            Some(Value::Number(n)) => *n as u32,
            _ => 0,
        };
        Ok(ToolExecutionResult {
            content: js(&format!("slot {slot}: sourdough drop 0{slot}:15")),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for SlotLookup {}

fn blocks(message: &Value) -> Vec<Value> {
    match message.get("content") {
        Some(Value::Array(blocks)) => blocks.clone(),
        _ => Vec::new(),
    }
}

fn member(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn text_of(message: &Value) -> String {
    match message.get("content") {
        Some(Value::String(text)) => text.to_string_lossy(),
        _ => blocks(message)
            .iter()
            .filter(|b| member(b, "type") == "text")
            .map(|b| member(b, "text"))
            .collect(),
    }
}

fn results_of(message: &Value) -> Vec<String> {
    blocks(message)
        .iter()
        .filter(|b| member(b, "type") == "tool_result")
        .map(|b| member(b, "tool_use_id"))
        .collect()
}

async fn run_image_task(interrupted: bool) {
    let issuing = Rc::new(Cell::new(false));
    let issued = Rc::new(Cell::new(0));
    let (asking, count) = (issuing.clone(), issued.clone());
    let script: Script = Box::new(move |_| {
        if !asking.get() {
            return Some(Ok(text_reply(
                "The morning ferry leaves from the east jetty.",
            )));
        }
        if count.get() >= TOOL_CALLS {
            return Some(Ok(text_reply(
                "Final answer: three slots clash with the ferry.",
            )));
        }
        let n = count.get() + 1;
        count.set(n);
        let mut input = Object::new();
        input.insert("slot", Value::Number(n as f64));
        Some(Ok(calls_reply(
            &format!("Checking slot {n}."),
            vec![call(
                &format!("lookup-{n}"),
                "slot_lookup",
                Value::Object(input),
            )],
        )))
    });
    let model = Model::new(script);
    model.vision.set(true);
    let channel: Rc<Chan> = Rc::default();
    let project = TempDir::new().unwrap();
    let mut opts = options(&model, vec![Rc::new(SlotLookup)], &channel, &project.path());
    opts.read_only = true;
    // The interactive default would end the run before the history reaches the cap.
    let mut task = DEFAULT_TASK_CONFIG.clone();
    task.interactive_max_iterations = 200.0;
    opts.task_config = Some(task);
    let orch = Orchestrator::new(opts).unwrap();

    // First message: a plain chat turn that ends with an answer (no tools).
    orch.handle_message(incoming(
        ChannelType::Telegram,
        "chat-1",
        None,
        "test-user",
        OLD_QUESTION,
    ))
    .await
    .unwrap();
    let calls_before = model.calls();
    assert!(calls_before > 0);
    if interrupted {
        let session = orch
            .session_manager_for_tests()
            .get_or_create_session("chat-1")
            .unwrap();
        let cut = sb_js::json::parse(
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"cut-1","name":"slot_lookup","input":{"slot":0}}]}"#,
        )
        .unwrap();
        session
            .borrow_mut()
            .messages
            .push(Rc::new(cut.as_object().unwrap().clone()));
    }

    // Second message: the image task; the provider then asks for 60 distinct tool calls.
    issuing.set(true);
    let mut message = incoming(
        ChannelType::Telegram,
        "chat-1",
        None,
        "test-user",
        TASK_TEXT,
    );
    message.attachments = Some(vec![Attachment {
        r#type: AttachmentType::Image,
        name: "timetable.png".to_owned(),
        url: None,
        data: Some(b"not-really-a-png".to_vec()),
        mime_type: Some("image/png".to_owned()),
        size: Some(16.0),
    }]);
    orch.handle_message(message).await.unwrap();

    let calls: Vec<Vec<Value>> = model.asked.borrow()[calls_before..]
        .iter()
        .map(|asked| {
            asked
                .messages
                .iter()
                .map(|m| sb_js::json::parse(&json_of(m)).unwrap())
                .collect()
        })
        .collect();
    let lengths: Vec<usize> = calls.iter().map(Vec::len).collect();
    assert_eq!(issued.get(), TOOL_CALLS);

    // The trim ran: the un-trimmed history grows by 2 per tool call.
    let produced = 3 + 2 * TOOL_CALLS;
    assert!(*lengths.iter().max().unwrap() < produced);
    let first_trimmed = (1..lengths.len())
        .find(|&i| lengths[i] < lengths[i - 1])
        .expect("no call showed a trimmed history");
    // The hard cap (2x the recommended 40) is what cuts a run whose task is multimodal.
    if !interrupted {
        assert!(lengths[first_trimmed - 1] + 2 > 2 * 40, "{lengths:?}");
    }

    for (i, history) in calls.iter().enumerate() {
        let head = &history[0];
        let task = history
            .iter()
            .find(|m| text_of(m).contains(TASK_TEXT))
            .unwrap_or_else(|| panic!("call {i} has no task turn"));
        assert!(
            blocks(task).iter().any(|b| member(b, "type") == "image"),
            "call {i} task image block"
        );
        if i >= first_trimmed {
            assert_eq!(head, task, "call {i} head is the task turn");
            assert!(
                !history.iter().any(|m| text_of(m).contains(OLD_QUESTION)),
                "call {i} old chat turn"
            );
        }
        // The history is one a provider accepts.
        assert_eq!(member(head, "role"), "user", "call {i} head role");
        assert!(results_of(head).is_empty(), "call {i} head tool_result");
        for m in 1..history.len() {
            let previous = &history[m - 1];
            let called: Vec<String> = match previous.get("tool_calls") {
                Some(Value::Array(made)) if member(previous, "role") == "assistant" => {
                    made.iter().map(|t| member(t, "id")).collect()
                }
                _ => Vec::new(),
            };
            for id in results_of(&history[m]) {
                assert!(
                    called.contains(&id),
                    "call {i} message {m} tool_result {id}"
                );
            }
        }
    }
    if interrupted {
        // The cut call was answered on the wire, and the task did not ride inside that answer.
        let first = &calls[0];
        let answer_at = first
            .iter()
            .position(|m| results_of(m).contains(&"cut-1".to_owned()))
            .expect("the interrupted call is answered");
        assert!(answer_at > 0);
        assert!(!text_of(&first[answer_at]).contains(TASK_TEXT));
        // The soft trim cut first; the hard cap still cuts later, with the task at the front.
        let hard_cut = (1..lengths.len())
            .find(|&i| lengths[i - 1] + 2 > 2 * 40 && lengths[i] < lengths[i - 1])
            .expect("a later call shows the hard-cap cut");
        assert!(hard_cut > first_trimmed, "{lengths:?}");
    }
}

#[test]
fn keeps_the_image_task_as_the_history_head_through_a_60_call_tool_loop() {
    run(async { run_image_task(false).await });
}

#[test]
fn keeps_it_when_the_old_turns_run_was_cut_off_mid_call_before_the_task_arrived() {
    run(async { run_image_task(true).await });
}

// ------------------------------- a refused write resolved by the run's own tool turns

const REJECTION: &str = "Self-managed write review rejected (background mode) for 'shell_exec': \
     shell command looks destructive. Choose a safer bounded operation and continue.";

#[test]
fn is_resolved_in_a_session_the_runs_own_tool_turns_built() {
    run(async {
        let built = build(|_| {});
        let sessions = built.orch.session_manager_for_tests();
        let session = sessions.get_or_create_session("c1").unwrap();
        let turn = async |call: ToolCall, content: &str, is_error: bool| {
            let result = ToolResult {
                tool_call_id: call.id.clone(),
                content: js(content),
                is_error: Some(is_error),
                metadata: None,
            };
            let answer = result.clone();
            let results = execute_and_track_tools(ExecuteAndTrackToolsParams {
                chat_id: "c1".to_owned(),
                response_text: js(""),
                tool_calls: vec![call],
                split: None,
                session: session.clone(),
                execute_tool_calls: Box::new(move |_, _| Box::pin(async move { Ok(vec![answer]) })),
                track: Box::new(|_, _, _| Ok(())),
            })
            .await
            .unwrap();
            // The message the run's own two writers make of the results.
            let state = create_initial_state(js("task"));
            let blocks = build_tool_result_content_blocks(None, &state, &results, None, &[]);
            session
                .borrow_mut()
                .messages
                .push(tool_turn_message(&blocks, &js("")));
        };
        let pending = |of: &sb_session::agents::orchestrator_session_manager::SessionRef| {
            sessions
                .get_pending_self_managed_write_rejection_visible_text(of, Some(&js("Done.")), None)
                .unwrap()
                .map(|t| t.to_string_lossy())
        };

        turn(
            call(
                "call-1",
                "shell_exec",
                object(&[("command", "rm -rf Assets/Scripts/Hud.cs")]),
            ),
            REJECTION,
            true,
        )
        .await;
        // Before the later write the refusal is pending, so the check itself is live here. A
        // copy, since a refusal is told once.
        let copy = Rc::new(std::cell::RefCell::new(session.borrow().clone()));
        assert!(pending(&copy).unwrap().contains("Execution stopped"));

        turn(
            call(
                "call-2",
                "file_write",
                object(&[
                    ("path", "Assets/Scripts/Hud.cs"),
                    ("content", "class Hud {}"),
                ]),
            ),
            "Wrote Assets/Scripts/Hud.cs (1 lines)",
            false,
        )
        .await;
        assert_eq!(pending(&session), None);
    });
}
