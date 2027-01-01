//! Cases of `orchestrator.test.ts`: plan review, questions asked in the background, the write
//! reviews, tool errors, session expiry and what counts as a write. Each test's doc comment is
//! the case's title.

#![allow(clippy::unwrap_used)]

mod ag2_main_support;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use ag2_main_support::*;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderResponse, ToolCall, UserContent,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_security::security::dm_policy::{AutonomousPreferences, DMPolicy};
use sb_tools::agents::tools::ask_user::AskUserTool;
use sb_tools::agents::tools::show_plan::ShowPlanTool;

/// An orchestrator that asks no confirmation.
fn unconfirmed(fx: &Fixture, tools: Vec<Rc<dyn ITool>>) -> OrchestratorOptions {
    let mut options = fx.options_with(tools);
    options.require_confirmation = false;
    options
}

fn build(options: OrchestratorOptions) -> Rc<Orchestrator> {
    Orchestrator::new(options).unwrap()
}

fn show_plan(id: &str, input: &str) -> ToolCall {
    call(id, "show_plan", input)
}

const PLAN: &str = r#"{"summary":"Inspect the failing workflow and land the minimal verified fix","steps":["Read the failing workflow output and inspect the related implementation files","Apply the minimal code change needed to remove the regression","Run the relevant verification command and confirm the fix holds"]}"#;

const ASKED_FIRST: &str = "Show me the plan before you touch the code.";

fn write_fix(id: &str) -> ToolCall {
    call(
        id,
        "file_write",
        r#"{"path":"src/fix.ts","content":"export const ok = true;"}"#,
    )
}

fn block_of(fx: &Fixture, n: usize) -> ResultBlock {
    tool_result_block(&fx.provider.chat_call(n)).unwrap()
}

fn all_results(fx: &Fixture) -> Vec<String> {
    fx.provider
        .chats()
        .iter()
        .flat_map(|c| tool_result_contents(c))
        .collect()
}

/// waits for approval when the user explicitly asked to review a plan first
#[test]
fn waits_for_approval_when_a_plan_review_was_asked_for() {
    run(|| async {
        let fx = Fixture::new();
        let orch = build(unconfirmed(&fx, vec![Rc::new(ShowPlanTool)]));
        *fx.channel.answer.borrow_mut() = "Approve".to_owned();
        fx.provider
            .once(says("Working on the failing workflow fix."))
            .once(uses("", vec![show_plan("tc-plan-explicit-review", PLAN)]))
            .once(says("Proceeding after plan approval."));
        say(&orch, "interactive-plan-approval", ASKED_FIRST).await;
        assert!(!fx.channel.confirmations.borrow().is_empty());
        assert!(block_of(&fx, 2).1.contains("Plan approved by user"));
    });
}

/// blocks write-capable actions after a plan is rejected
#[test]
fn blocks_write_capable_actions_after_a_plan_is_rejected() {
    run(|| async {
        let fx = Fixture::new();
        let orch = build(unconfirmed(
            &fx,
            vec![Rc::new(ShowPlanTool), fx.write.clone()],
        ));
        let once = "Reject".to_owned();
        fx.channel.answers_once.borrow_mut().push_back(once);
        fx.provider
            .once(says("Working on the failing workflow fix."))
            .once(uses(
                "",
                vec![show_plan("tc-plan-reject-write-guard", PLAN)],
            ))
            .once(says(
                "The plan was rejected; I will still attempt the write.",
            ))
            .once(uses("", vec![write_fix("tc-write-after-plan-reject")]))
            .once(says("Plan revision required."));
        say(&orch, "interactive-plan-reject", ASKED_FIRST).await;

        assert_eq!(fx.write.count(), 0);
        assert!(
            all_results(&fx)
                .iter()
                .any(|c| c.contains("Plan approval is still required"))
        );
        // The parked review belongs to the person who asked for the plan: only their approval
        // clears it, not another member's in the same chat.
        let policy = orch.interaction_policy_for_tests();
        let requested_by = |p: &sb_agent::agents::orchestrator::SharedInteractionPolicy| {
            p.0.borrow()
                .get("interactive-plan-reject")
                .map(|g| g.requested_by.clone())
        };
        assert_eq!(requested_by(&policy).as_deref(), Some("user1"));
        assert!(
            policy
                .0
                .borrow_mut()
                .note_user_message("interactive-plan-reject", &js("ok"), "user2")
                .unwrap()
                .is_none()
        );
        assert!(requested_by(&policy).is_some());
    });
}

/// cancels write operation when user denies confirmation
#[test]
fn cancels_a_write_when_the_user_denies_it() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(says("Plan: write the file."))
            .once(uses(
                "",
                vec![call("tc1", "file_write", r#"{"path":"../output.cs"}"#)],
            ))
            .once(says("Understood."));
        *fx.channel.answer.borrow_mut() = "No".to_owned();
        let orch = fx.orch();
        say(&orch, "chat1", "Write the file").await;
        assert_eq!(fx.write.count(), 0);
        assert!(block_of(&fx, 2).1.contains("Operation cancelled"));
    });
}

fn read_only_case(
    fx: &Fixture,
    mut options: OrchestratorOptions,
    plan: &str,
    name: &str,
    input: &str,
) -> Rc<Orchestrator> {
    options.read_only = true;
    fx.provider
        .once(says(plan))
        .once(uses("", vec![call("tc1", name, input)]))
        .once(says("Blocked."));
    build(options)
}

/// filters blocked tools from the model and returns a read-only stub for blocked calls
#[test]
fn filters_blocked_tools_and_stubs_blocked_calls() {
    run(|| async {
        let fx = Fixture::new();
        let orch = read_only_case(
            &fx,
            fx.options(),
            "Plan: try to write the file.",
            "file_write",
            r#"{"path":"output.cs"}"#,
        );
        say(&orch, "chat1", "Try to write a file").await;
        let first = fx.provider.chat_call(0);
        assert!(first.system.contains("READ-ONLY MODE ACTIVE"));
        assert_eq!(first.tools, ["file_read"]);
        assert_eq!(fx.write.count(), 0);
        let block = block_of(&fx, 2);
        assert!(block.1.contains("disabled in read-only mode"));
        assert_eq!(block.2, Some(true));
    });
}

/// withholds and refuses a tool whose metadata is not read-only even when its name is on no list
#[test]
fn withholds_a_writer_whose_name_is_on_no_list() {
    run(|| async {
        let fx = Fixture::new();
        let writer = MockTool::new("vault_note_writer_x");
        let mut options = fx.options_with(vec![fx.read.clone(), writer.clone()]);
        let of = |name: &str, read_only: bool| {
            (
                name.to_owned(),
                sb_agent::agents::orchestrator::WorkerToolMetadata {
                    read_only: Some(read_only),
                    control_plane_only: None,
                    requires_bridge: None,
                    available: None,
                    availability_reason: None,
                },
            )
        };
        let known = [of("file_read", true), of("vault_note_writer_x", false)];
        options.live_tool_metadata = Some(Rc::new(RefCell::new(known.into_iter().collect())));
        let orch = read_only_case(
            &fx,
            options,
            "Plan: write a note.",
            "vault_note_writer_x",
            r#"{"path":"a.md","content":"x"}"#,
        );
        say(&orch, "chat1", "Write a note").await;
        assert_eq!(fx.provider.chat_call(0).tools, ["file_read"]);
        assert_eq!(writer.count(), 0);
        let block = block_of(&fx, 2);
        assert!(
            block
                .1
                .contains("'vault_note_writer_x' is disabled in read-only mode")
        );
        assert_eq!(block.2, Some(true));
    });
}

fn autonomous_policy(chat_id: &str) -> Rc<DMPolicy> {
    let policy = Rc::new(DMPolicy::new());
    policy.init_from_profile(
        chat_id,
        AutonomousPreferences {
            autonomous_mode: true,
            autonomous_expires_at: None,
        },
        None,
    );
    policy
}

async fn plan_in_autonomous_mode(
    chat_id: &str,
    id: &str,
    plan: &str,
    answer: &str,
) -> (Fixture, ResultBlock) {
    let fx = Fixture::new();
    let mut options = unconfirmed(&fx, vec![Rc::new(ShowPlanTool)]);
    options.dm_policy = Some(autonomous_policy(chat_id));
    let orch = build(options);
    fx.provider
        .once(says("Working on the task autonomously."))
        .once(uses("", vec![show_plan(id, plan)]))
        .once(says(answer));
    say(&orch, chat_id, "Handle this task autonomously").await;
    let block = block_of(&fx, 2);
    (fx, block)
}

/// self-reviews and auto-approves strong plans in autonomous mode
#[test]
fn self_reviews_and_approves_strong_plans() {
    run(|| async {
        let plan = PLAN.replacen(
            "]}",
            r#"],"reasoning":"This keeps the change small and verified before completion."}"#,
            1,
        );
        let (fx, block) =
            plan_in_autonomous_mode("auto-plan", "tc-plan", &plan, "Proceeding.").await;
        assert!(fx.channel.confirmations.borrow().is_empty());
        assert!(block.1.contains("Autonomous plan review passed"));
        assert!(
            block
                .1
                .contains("Proceed without waiting for user approval")
        );
        assert_eq!(block.2, Some(false));
    });
}

/// rejects weak plans in autonomous mode and asks the agent to revise them
#[test]
fn rejects_weak_plans_and_asks_for_a_revision() {
    run(|| async {
        let (fx, block) = plan_in_autonomous_mode(
            "auto-plan-reject",
            "tc-plan-reject",
            r#"{"summary":"Do stuff","steps":["TODO","Wait for approval"]}"#,
            "Reworking the plan.",
        )
        .await;
        assert!(fx.channel.confirmations.borrow().is_empty());
        assert!(block.1.contains("Autonomous plan review rejected"));
        assert!(
            block
                .1
                .contains("Revise the plan with concrete, executable, non-interactive steps")
        );
        assert_eq!(block.2, Some(false));
    });
}

fn on(channel: &str, chat_id: &str) -> Background {
    Background {
        channel_type: Some(channel.to_owned()),
        ..chat(chat_id)
    }
}

/// fails closed for explicit plan-review requests in background mode
#[test]
fn fails_closed_for_plan_review_requests_in_the_background() {
    run(|| async {
        let fx = Fixture::new();
        let orch = build(unconfirmed(
            &fx,
            vec![Rc::new(ShowPlanTool), fx.write.clone()],
        ));
        fx.provider
            .once(says("Working on the failing workflow fix."))
            .once(uses(
                "",
                vec![
                    show_plan("tc-bg-plan-review", PLAN),
                    write_fix("tc-bg-write-without-plan-approval"),
                ],
            ))
            .once(says("Waiting for user plan approval."));
        background(&orch, ASKED_FIRST, on("cli", "bg-explicit-plan-review")).await;
        assert_eq!(fx.write.count(), 0);
        let gate = block_of(&fx, 2);
        assert!(
            gate.1
                .contains("Present the plan in your next user-facing response")
        );
        assert_eq!(gate.2, Some(true));
        assert!(
            all_results(&fx)
                .iter()
                .any(|c| c.contains("Plan approval is still required"))
        );
    });
}

/// wraps raw background planning drafts in plan-review framing when the user explicitly asked
/// for a plan first
#[test]
fn wraps_raw_planning_drafts_in_plan_review_framing() {
    run(|| async {
        let fx = Fixture::new();
        let orch = build(unconfirmed(&fx, vec![fx.read.clone()]));
        fx.provider
            .once(says("Working on the requested change."))
            .once(says(
                "Execution plan:\n\n1. Read the failing implementation.\n2. Apply the minimal verified fix.\n3. Run the relevant verification command.",
            ));
        let result = background(&orch, ASKED_FIRST, on("daemon", "bg-raw-plan-review")).await;
        assert!(result.contains("Plan review requested before execution."));
        assert!(result.contains(
            "Reply with your approval or requested changes before write-capable execution continues."
        ));
    });
}

/// resolves confirmation-like ask_user calls during background execution without waiting
#[test]
fn resolves_confirmation_like_questions_in_the_background() {
    run(|| async {
        let fx = Fixture::new();
        let orch = build(unconfirmed(&fx, vec![Rc::new(AskUserTool)]));
        fx.provider
            .once(says("Working on the verified fix."))
            .once(uses(
                "",
                vec![call(
                    "tc-ask-bg",
                    "ask_user",
                    r#"{"question":"Should I proceed with the verified implementation?","options":["Proceed","Cancel"],"recommended":"Proceed","context":"The implementation is ready and the relevant checks passed."}"#,
                )],
            ))
            .once(says("Done."));
        background(&orch, "Apply the verified fix", on("cli", "bg-ask-review")).await;
        assert!(fx.channel.confirmations.borrow().is_empty());
        let block = block_of(&fx, 2);
        assert!(
            block
                .1
                .contains("Autonomous question review (background mode)")
        );
        assert!(block.1.contains("Selected \"Proceed\""));
        assert_eq!(block.2, Some(false));
    });
}

/// keeps partial-closure runtime hypotheses internal during background execution
#[test]
fn keeps_partial_closure_hypotheses_internal_in_the_background() {
    run(|| async {
        let fx = Fixture::new();
        let orch = build(unconfirmed(&fx, vec![fx.read.clone()]));
        let read = |id: &str, path: &str| call(id, "file_read", &format!(r#"{{"path":"{path}"}}"#));
        let clean = || says(r#"{"status":"clean","summary":"No issues found."}"#);
        fx.provider
            .once(uses(
                "Inspecting the runtime path first.",
                vec![read("tc-bg-runtime-read-1", "Assets/Scripts/ArrowInputSystem.cs")],
            ))
            .once(says(
                "Build successful. Strada.Core compatible fixes are complete.\n\nRemaining potential issues:\n- ArrowInputSystem may still scan every arrow on input.\n- If the freeze continues, inspect Unity Profiler CPU Usage and Call Stack.\nDONE",
            ))
            .once(says(
                r#"{"decision":"approve","summary":"The compile fix is clean, but the runtime freeze still has open hypotheses.","closureStatus":"partial","openInvestigations":["ArrowInputSystem input path still needs profiler-backed verification."],"findings":[],"requiredActions":["Continue investigating the runtime failing path before declaring completion."],"reviews":{"security":"clean","code":"clean","simplify":"clean"},"logStatus":"clean"}"#,
            ))
            .once(uses(
                "Continuing with runtime-path inspection.",
                vec![read("tc-bg-runtime-read-2", "Assets/Scripts/GameRenderer.cs")],
            ))
            .once(says(
                "Root cause verified: ArrowInputSystem performs an O(n) entity scan on every input turn and was causing the freeze.\nDONE",
            ))
            .once(clean())
            .once(clean())
            .once(clean())
            .once(says(
                r#"{"decision":"approve","summary":"The real runtime issue is now verified cleanly.","closureStatus":"verified","openInvestigations":[],"findings":[],"requiredActions":[],"reviews":{"security":"clean","code":"clean","simplify":"clean"},"logStatus":"clean"}"#,
            ));
        let result = background(
            &orch,
            "Analyze why the Unity editor freezes and keep going until the real issue is verified",
            on("daemon", "bg-partial-runtime-closure"),
        )
        .await;
        // A user turn whose content is a string.
        let asked = |m: &ConversationMessage| {
            matches!(m, ConversationMessage::User(u) if matches!(&u.content, UserContent::Text(t)
                if t.to_string_lossy().contains("[VISIBILITY REVIEW REQUIRED]")))
        };
        assert!(
            fx.provider
                .chats()
                .iter()
                .any(|c| c.messages.iter().any(asked))
        );
        assert!(result.contains("Root cause verified"));
        assert!(!result.contains("Remaining potential issues"));
    });
}

struct Shell {
    fx: Fixture,
    tool: Rc<MockTool>,
    orch: Rc<Orchestrator>,
}

/// `createMockTool("shell_exec")` behind required confirmations.
fn shell() -> Shell {
    let fx = Fixture::new();
    let tool = MockTool::new("shell_exec");
    let orch = build(fx.options_with(vec![tool.clone()]));
    Shell { fx, tool, orch }
}

fn shell_call(id: &str, input: &str) -> Answer {
    uses("", vec![call(id, "shell_exec", input)])
}

/// auto-approves safe write operations during background execution without waiting
#[test]
fn approves_safe_writes_in_the_background_without_waiting() {
    run(|| async {
        let s = shell();
        s.fx.provider
            .once(says("Working on the test-suite run."))
            .once(shell_call("tc-shell-bg", r#"{"command":"npm test"}"#))
            .once(says(
                r#"{"decision":"approve","reason":"Running the test suite is directly aligned with the task and bounded.","taskAligned":true,"bounded":true}"#,
            ))
            .once(says("Done."));
        background(&s.orch, "Run the test suite", on("cli", "bg-safe-shell")).await;
        assert!(s.fx.channel.confirmations.borrow().is_empty());
        assert!(
            s.fx.provider
                .chat_call(2)
                .system
                .contains("shell safety arbiter")
        );
        assert!(s.tool.count() > 0);
        assert_eq!(s.tool.input(0), val(r#"{"command":"npm test"}"#));
        assert_eq!(
            s.tool.calls.borrow()[0].1.chat_id.as_deref(),
            Some("bg-safe-shell")
        );
    });
}

/// approves bounded verification shell chains via fallback review when the reviewer is
/// inconclusive
#[test]
fn approves_bounded_verification_chains_when_the_reviewer_is_inconclusive() {
    run(|| async {
        let s = shell();
        let input = r#"{"command":"test -f Assets/paor-proof.txt && grep -qx 'paor ok' Assets/paor-proof.txt"}"#;
        s.fx.provider
            .once(says("Working on the proof-file verification."))
            .once(shell_call("tc-shell-fallback", input))
            .once(says("I am not sure."))
            .once(says("Done."));
        background(
            &s.orch,
            "Verify the proof file",
            on("cli", "bg-safe-shell-fallback"),
        )
        .await;
        assert!(s.tool.count() > 0);
        assert_eq!(s.tool.input(0), val(input));
        assert_eq!(
            s.tool.calls.borrow()[0].1.chat_id.as_deref(),
            Some("bg-safe-shell-fallback")
        );
    });
}

/// rejects shell commands that the orchestrator review marks as unrelated
#[test]
fn rejects_shell_commands_the_review_marks_unrelated() {
    run(|| async {
        let s = shell();
        s.fx.provider
            .once(says("Working on the workspace cleanup."))
            .once(shell_call(
                "tc-shell-bg-reject",
                r#"{"command":"cat ~/.ssh/config"}"#,
            ))
            .once(says(
                r#"{"decision":"reject","reason":"The command is unrelated to the requested coding task and probes sensitive host data.","taskAligned":false,"bounded":false}"#,
            ))
            .once(says("Adjusted."));
        background(&s.orch, "Clean the workspace", on("cli", "bg-danger-shell")).await;
        assert!(s.fx.channel.confirmations.borrow().is_empty());
        assert_eq!(s.tool.count(), 0);
        let block = block_of(&s.fx, 3);
        assert!(
            block
                .1
                .contains("Self-managed write review rejected (background mode)")
        );
        assert!(block.1.contains("unrelated to the requested coding task"));
        assert_eq!(block.2, Some(true));
    });
}

/// The arbiter rejects with `verdict`; every other call takes the next of `turns`, then stops.
fn arbitrated(verdict: &str, turns: Vec<ProviderResponse>) -> Answer {
    let verdict = response(verdict, Vec::new());
    let turns = RefCell::new(VecDeque::from(turns));
    computed(move |c| {
        if c.system.contains("shell safety arbiter") {
            return verdict.clone();
        }
        let next = turns.borrow_mut().pop_front();
        next.unwrap_or_else(|| response("Stopped.", Vec::new()))
    })
}

/// refuses a destructive act chained after an allowlisted command, whatever the reviewer says
#[test]
fn refuses_a_destructive_act_chained_after_an_allowed_command() {
    run(|| async {
        let s = shell();
        s.fx.provider.always(arbitrated(
            r#"{"decision":"reject","reason":"deletes the tree","taskAligned":false,"bounded":false}"#,
            vec![
                response("Checking the working tree.", Vec::new()),
                response(
                    "",
                    vec![call(
                        "tc-shell-chained",
                        "shell_exec",
                        r#"{"command":"git status; find . -delete"}"#,
                    )],
                ),
            ],
        ));
        background(
            &s.orch,
            "Check the working tree",
            on("cli", "bg-chained-destructive-shell"),
        )
        .await;
        assert_eq!(s.tool.count(), 0);
        assert!(
            all_results(&s.fx)
                .iter()
                .any(|c| c.contains("shell command looks destructive"))
        );
    });
}

struct Lease(String);

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease-review".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        self.0.clone()
    }
    fn lease_root(&self) -> String {
        self.0.clone()
    }
    fn path(&self) -> String {
        self.0.clone()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Err(AppError::new("the original's lease has no commit"))
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

#[cfg(not(windows))]
const UNITY: &str = "/Applications/Unity/Hub/Editor/6000.0.58f2/Unity.app/Contents/MacOS/Unity";
/// Under a Windows root only the Hub's Windows editor is the project's own tool.
#[cfg(windows)]
const UNITY: &str = r#""C:\Program Files\Unity\Hub\Editor\6000.0.58f2\Editor\Unity.exe""#;

/// A source tree and a lease of it that alone has `Assets/Scripts/New.cs`.
struct Leased {
    source: Fixture,
    lease: sb_replay::TempDir,
}

impl Leased {
    fn new() -> Self {
        let source = Fixture::new();
        let lease = sb_replay::TempDir::new().unwrap();
        for root in [source.path(), lease.path().to_owned()] {
            std::fs::create_dir_all(format!("{root}/Assets/Scripts")).unwrap();
        }
        std::fs::write(
            format!("{}/Assets/Scripts/New.cs", lease.path()),
            "public class New {}\n",
        )
        .unwrap();
        Self { source, lease }
    }

    /// `runLeasedShell`: the shell tool and every tool result the calls of this run were sent.
    async fn run(
        &self,
        chat_id: &str,
        command: &str,
        directory: Option<&str>,
    ) -> (Rc<MockTool>, Vec<String>) {
        let tool = MockTool::new("shell_exec");
        let orch = build(self.source.options_with(vec![tool.clone()]));
        let mut input = sb_js::json::Object::new();
        input.insert("command", Value::from(command));
        if let Some(directory) = directory {
            input.insert("working_directory", Value::from(directory));
        }
        let mut shell_use = call(&format!("tc-{chat_id}"), "shell_exec", "{}");
        shell_use.input = Value::Object(input);
        self.source.provider.always(arbitrated(
            r#"{"decision":"reject","reason":"looks destructive","taskAligned":true,"bounded":false}"#,
            vec![
                response("Working in the workspace.", Vec::new()),
                response("", vec![shell_use]),
            ],
        ));
        let before = self.source.provider.chat_count();
        let options = Background {
            workspace_lease: Some(Rc::new(Lease(self.lease.path().to_owned()))),
            workspace_lease_retained: Some(false),
            ..on("cli", chat_id)
        };
        background(&orch, "Work on the game", options).await;
        let results = self.source.provider.chats()[before..]
            .iter()
            .flat_map(|c| tool_result_contents(c))
            .collect();
        (tool, results)
    }
}

/// leaves `git checkout <a file only the lease has>` to the reviewer
#[test]
fn leaves_a_checkout_of_a_lease_only_file_to_the_reviewer() {
    run(|| async {
        let leased = Leased::new();
        let (tool, results) = leased
            .run(
                "bg-lease-checkout",
                "git checkout Assets/Scripts/New.cs",
                None,
            )
            .await;
        assert_eq!(tool.count(), 0);
        assert!(
            results
                .iter()
                .any(|c| c.contains("Self-managed write review rejected"))
        );
    });
}

/// leaves the checkout to the reviewer when the working_directory makes it name the file
#[test]
fn leaves_the_checkout_to_the_reviewer_under_a_working_directory() {
    run(|| async {
        let leased = Leased::new();
        let (tool, results) = leased
            .run(
                "bg-lease-checkout-wd",
                "git checkout New.cs",
                Some("Assets/Scripts"),
            )
            .await;
        assert_eq!(tool.count(), 0);
        assert!(
            results
                .iter()
                .any(|c| c.contains("Self-managed write review rejected"))
        );
    });
}

/// pre-approves Unity batchmode against the lease, by its own path or the source path
#[test]
fn pre_approves_unity_batchmode_against_the_lease() {
    run(|| async {
        let leased = Leased::new();
        let tests_of = |root: &str| format!("{UNITY} -batchmode -runTests -projectPath {root}");
        let (by_lease, _) = leased
            .run("bg-lease-unity", &tests_of(&leased.lease.path()), None)
            .await;
        assert_eq!(by_lease.count(), 1);
        let (by_source, _) = leased
            .run("bg-lease-unity-src", &tests_of(&leased.source.path()), None)
            .await;
        assert_eq!(by_source.count(), 1);
    });
}

/// One failing tool call between the plan and the answer.
async fn one_tool_turn(
    fx: &Fixture,
    (text, plan): (&str, &str),
    name: &str,
    input: &str,
    last: &str,
) {
    fx.provider
        .once(says(plan))
        .once(uses("", vec![call("tc1", name, input)]))
        .once(says(last));
    let orch = fx.orch();
    say(&orch, "chat1", text).await;
}

const READING: (&str, &str) = ("Read the file", "Plan: read the file.");

/// returns error result for unknown tool
#[test]
fn returns_an_error_result_for_an_unknown_tool() {
    run(|| async {
        let fx = Fixture::new();
        one_tool_turn(
            &fx,
            ("Do something", "Plan: try the requested tool."),
            "nonexistent_tool",
            "{}",
            "Noted.",
        )
        .await;
        assert!(fx.provider.chat_count() >= 3);
        let block = block_of(&fx, 2);
        assert!(block.1.contains("unknown tool"));
        assert_eq!(block.2, Some(true));
    });
}

fn throws_once(fx: &Fixture, message: &'static str) {
    fx.read
        .once(Rc::new(move |_, _| Err(AppError::new(message))));
}

/// returns error result when tool execution throws
#[test]
fn returns_an_error_result_when_a_tool_throws() {
    run(|| async {
        let fx = Fixture::new();
        throws_once(&fx, "disk failure");
        one_tool_turn(
            &fx,
            READING,
            "file_read",
            r#"{"path":"bad.cs"}"#,
            "Something went wrong.",
        )
        .await;
        let block = block_of(&fx, 2);
        assert!(block.1.contains("Tool execution failed"), "{}", block.1);
        assert_eq!(block.2, Some(true));
    });
}

/// gives the model a thrown tool error as itself, not as an AI-provider diagnosis
#[test]
fn gives_the_model_a_thrown_tool_error_as_itself() {
    run(|| async {
        let fx = Fixture::new();
        throws_once(
            &fx,
            "ENOENT: no such file or directory, open 'Assets/Scripts/Networking/PlayerSync.cs'",
        );
        one_tool_turn(
            &fx,
            READING,
            "file_read",
            r#"{"path":"Assets/Scripts/Networking/PlayerSync.cs"}"#,
            "The file is missing.",
        )
        .await;
        let block = block_of(&fx, 2);
        assert!(block.1.contains("ENOENT"));
        assert!(!block.1.contains("AI provider"));
        assert_eq!(block.2, Some(true));
    });
}

/// cleanupSessions removes expired sessions
#[test]
fn cleanup_sessions_removes_expired_sessions() {
    run(|| async {
        let fx = Fixture::new();
        let orch = fx.orch();
        say(&orch, "old-session", "Hello").await;
        assert_eq!(fx.provider.chat_count(), 2);
        sb_rt::sleep(3_600_001.0).await;
        orch.cleanup_sessions(None).unwrap();
        say(&orch, "old-session", "Hello again").await;
        assert_eq!(fx.provider.chat_count(), 4);
    });
}

async fn first_prompt(chat_id: &str, reply: &str, text: &str) -> String {
    let fx = Fixture::new();
    fx.provider.always(says(reply));
    let orch = fx.orch();
    say(&orch, chat_id, text).await;
    fx.provider.chat_call(0).system.clone()
}

/// includes capability manifest in system prompt sent to provider
#[test]
fn includes_the_capability_manifest_in_the_system_prompt() {
    run(|| async {
        let prompt = first_prompt("manifest-check", "Hello!", "What can you do?").await;
        for needle in [
            "Agent Capability Manifest",
            "Goal Decomposition",
            "Learning Pipeline",
            "Introspection",
        ] {
            assert!(prompt.contains(needle), "{needle}");
        }
    });
}

/// includes exact-target execution priority when the user names a file target
#[test]
fn includes_exact_target_execution_priority() {
    run(|| async {
        let prompt = first_prompt(
            "target-priority-check",
            "Tamam",
            "Temp altında `strada_autonomy_smoke.txt` oluştur.",
        )
        .await;
        for needle in [
            "## Execution Priority",
            "The user named explicit targets:",
            "Temp",
            "strada_autonomy_smoke.txt",
            "Do not reinterpret project paths like `Temp/...` as absolute OS paths like `/tmp/...`",
            "Do not stop on a plan, checklist, or progress memo after a direct target operation.",
            "Do not widen verification to repository-wide build, test, or quality checks",
        ] {
            assert!(prompt.contains(needle), "{needle}");
        }
    });
}

async fn say_u1(orch: &Rc<Orchestrator>, chat_id: &str, text: &str) {
    let mut incoming = message(chat_id, text);
    incoming.user_id = "u1".to_owned();
    orch.handle_message(incoming).await.unwrap();
}

/// treats file_write as a write operation
#[test]
fn treats_file_write_as_a_write_operation() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(says("Plan: write the file."))
            .once(uses(
                "",
                vec![call("tc1", "file_write", r#"{"path":"../f.cs"}"#)],
            ))
            .once(says("Done."));
        let orch = fx.orch();
        say_u1(&orch, "c1", "write").await;
        assert!(!fx.channel.confirmations.borrow().is_empty());
    });
}

/// does not treat file_read as a write operation
#[test]
fn does_not_treat_file_read_as_a_write_operation() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(uses(
                "",
                vec![call("tc1", "file_read", r#"{"path":"f.cs"}"#)],
            ))
            .once(says("Done."));
        let orch = fx.orch();
        say_u1(&orch, "c2", "read").await;
        assert!(fx.channel.confirmations.borrow().is_empty());
    });
}

/// treats strada_create_system as a write operation
///
/// The original also sets the direct-message policy's default level. Only `getSessionPrefs`
/// reads it, which the orchestrator never calls, and the policy here has no such setting.
#[test]
fn treats_strada_create_system_as_a_write_operation() {
    run(|| async {
        let fx = Fixture::new();
        let tool = MockTool::new("strada_create_system");
        let orch = build(fx.options_with(vec![tool.clone()]));
        fx.provider
            .once(says("Plan: create the system."))
            .once(uses(
                "",
                vec![call(
                    "tc1",
                    "strada_create_system",
                    r#"{"name":"TestSystem"}"#,
                )],
            ))
            .once(says("Created."));
        say_u1(&orch, "c3", "create system").await;
        // Judged as a write, and approved: a generator only adds.
        assert!(orch.is_write_operation_for_tests("strada_create_system"));
        assert!(fx.channel.confirmations.borrow().is_empty());
        assert!(tool.count() > 0);
    });
}
