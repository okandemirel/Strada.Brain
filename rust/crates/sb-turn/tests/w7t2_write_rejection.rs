//! `write-rejection-report.test.ts`: the unit is `SessionManager` (sb-session), with the run's
//! own tool turn from sb-turn.
#![allow(clippy::unwrap_used)]

mod w7t2_end_turn_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_contracts::agents::providers::provider_core_interface::{
    MessageContent, ToolCall, ToolResult,
};
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_session::agents::orchestrator_session_manager::{
    InteractionPolicy, Session, SessionManager, SessionManagerDeps, SessionRef,
};
use sb_turn::agents::orchestrator_loop_shared::{
    ExecuteAndTrackToolsParams, execute_and_track_tools,
};
use sb_turn::agents::orchestrator_loop_utils::build_tool_result_content_blocks;
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;
use w7t2_end_turn_support::{js, world as run_world};

const REJECTION: &str = "Self-managed write review rejected (background mode) for 'shell_exec': \
                         shell command looks destructive. Choose a safer bounded operation and \
                         continue.";

fn world(body: impl FnOnce() + 'static) {
    run_world(async move { body() });
}

struct Silent;

#[async_trait::async_trait(?Send)]
impl IChannelSender for Silent {
    async fn send_text(&self, _chat_id: &str, _text: &JsString) -> Result<(), AppError> {
        Ok(())
    }

    async fn send_markdown(
        &self,
        _chat_id: &str,
        _markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl InteractionPolicy for Silent {
    fn get(&self, _chat_id: &str) -> Option<InteractionGateState> {
        None
    }
}

fn manager() -> Rc<SessionManager> {
    SessionManager::new(SessionManagerDeps {
        channel: Rc::new(Silent),
        interaction_policy: Rc::new(Silent),
        active_goal_trees: Rc::default(),
        pending_resume_trees: Rc::default(),
        memory_manager: None,
        session_summarizer: None,
        re_retrieval_config: None,
        embedding_provider: None,
        rag_pipeline: None,
        instinct_retriever: None,
        event_emitter: None,
        task_execution_store: None,
        sessions_dir: None,
    })
    .unwrap()
}

fn told_by(
    manager: &SessionManager,
    session: &SessionRef,
    draft: &str,
    writes: Option<&dyn Fn(&str) -> bool>,
) -> Option<String> {
    manager
        .get_pending_self_managed_write_rejection_visible_text(session, Some(&js(draft)), writes)
        .unwrap()
        .map(|t| t.to_string_lossy())
}

/// A new manager each time, as `manager()` in the original.
fn told(
    session: &SessionRef,
    draft: &str,
    writes: Option<&dyn Fn(&str) -> bool>,
) -> Option<String> {
    told_by(&manager(), session, draft, writes)
}

fn stops(told: Option<String>) -> bool {
    told.is_some_and(|t| t.contains("Execution stopped"))
}

fn s(text: &str) -> Value {
    Value::from(text)
}

fn obj<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(
        members
            .into_iter()
            .filter(|(_, v)| !matches!(v, Value::Undefined))
            .collect(),
    )
}

fn holding(messages: Vec<Value>) -> SessionRef {
    Rc::new(RefCell::new(Session {
        messages: messages
            .iter()
            .map(|m| Rc::new(m.as_object().unwrap().clone()))
            .collect(),
        ..Session::default()
    }))
}

fn turn(role: &str, content: Value) -> Value {
    obj([("role", s(role)), ("content", content)])
}

fn answer(id: &str, content: &str, is_error: Option<bool>) -> Value {
    obj([
        ("type", s("tool_result")),
        ("tool_use_id", s(id)),
        ("content", s(content)),
        ("is_error", is_error.map_or(Value::Undefined, Value::Bool)),
    ])
}

fn calls(list: Vec<(String, &str, Value)>) -> Value {
    let calls = list
        .into_iter()
        .map(|(id, name, input)| obj([("id", s(&id)), ("name", s(name)), ("input", input)]))
        .collect();
    obj([
        ("role", s("assistant")),
        ("content", s("")),
        ("tool_calls", Value::Array(calls)),
    ])
}

fn empty() -> Value {
    json::parse("{}").unwrap()
}

/// `sessionWith(REJECTION)`.
fn refused() -> SessionRef {
    holding(vec![turn(
        "user",
        Value::Array(vec![answer("t1", REJECTION, None)]),
    )])
}

struct Later<'a> {
    name: &'a str,
    content: String,
    is_error: Option<bool>,
    input: Value,
}

fn later<'a>(name: &'a str, content: &str) -> Later<'a> {
    Later {
        name,
        content: content.to_owned(),
        is_error: None,
        input: empty(),
    }
}

/// `sessionAfterRejection`.
fn after_rejection(later: Later<'_>) -> SessionRef {
    holding(vec![
        calls(vec![("t1".to_owned(), "shell_exec", empty())]),
        turn(
            "user",
            Value::Array(vec![answer("t1", REJECTION, Some(true))]),
        ),
        calls(vec![("t2".to_owned(), later.name, later.input)]),
        turn(
            "user",
            Value::Array(vec![answer("t2", &later.content, later.is_error)]),
        ),
    ])
}

fn shell_ok(command: &str, stdout: &str) -> String {
    format!("$ {command}\nExit code: 0 | Duration: 1ms\n\n--- stdout ---\n{stdout}")
}

fn shell(command: &str, content: String) -> Later<'static> {
    Later {
        name: "shell_exec",
        content,
        is_error: None,
        input: obj([("command", s(command))]),
    }
}

/// A call tolerated through `ok_exit_codes: [0, 1]`.
fn tolerated(command: &str, content: String) -> Later<'static> {
    let codes = Value::Array(vec![Value::Number(0.0), Value::Number(1.0)]);
    Later {
        is_error: Some(false),
        input: obj([("command", s(command)), ("ok_exit_codes", codes)]),
        ..shell(command, content)
    }
}

/// The report after a later call, with metadata saying every tool writes.
fn told_after(later: Later<'_>) -> Option<String> {
    told(&after_rejection(later), "Done.", Some(&|_| true))
}

fn stopped(command: &str) {
    let text = told_after(shell(command, shell_ok(command, "ok")));
    assert!(stops(text), "{command}");
}

fn resolved(command: &str) {
    let text = told_after(shell(command, shell_ok(command, "ok")));
    assert_eq!(text, None, "{command}");
}

#[test]
fn reports_it_once() {
    world(|| {
        let manager = manager();
        let session = refused();
        assert!(stops(told_by(&manager, &session, "ok", None)));
        assert_eq!(told_by(&manager, &session, "ok", None), None);
    });
}

#[test]
fn tells_the_run_what_it_can_do_instead_of_naming_a_machine_that_does_not_exist() {
    world(|| {
        let text = told(&refused(), "ok", None).unwrap();
        assert!(text.contains("shell command looks destructive"));
        assert!(text.contains("narrower command"));
        assert!(!text.contains("No safer bounded replacement"));
    });
}

#[test]
fn says_nothing_when_the_turn_produced_real_work() {
    world(|| {
        let draft = "I read the config and found the module registration is missing.";
        assert_eq!(told(&refused(), draft, None), None);
    });
}

#[test]
fn is_resolved_by_a_later_successful_write() {
    world(|| {
        let session = after_rejection(later(
            "file_write",
            "Wrote Assets/Scripts/Hud.cs (42 lines)",
        ));
        assert_eq!(told(&session, "Done.", None), None);
    });
}

/// One tool turn through the run's own two writers.
async fn tool_turn(session: &SessionRef, call: ToolCall, content: &str, is_error: bool) {
    let result = ToolResult {
        tool_call_id: call.id.clone(),
        content: js(content),
        is_error: Some(is_error),
        metadata: None,
    };
    let results = execute_and_track_tools(ExecuteAndTrackToolsParams {
        chat_id: "c1".to_owned(),
        response_text: JsString::default(),
        tool_calls: vec![call],
        split: None,
        session: Rc::clone(session),
        execute_tool_calls: Box::new(move |_, _| Box::pin(async move { Ok(vec![result]) })),
        track: Box::new(|_, _, _| Ok(())),
    })
    .await
    .unwrap();
    let state = create_initial_state(js("task"));
    let blocks = build_tool_result_content_blocks(None, &state, &results, None, &[]);
    let blocks = blocks
        .into_iter()
        .map(|block| match block {
            MessageContent::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => obj([
                ("type", s("tool_result")),
                ("tool_use_id", s(&tool_use_id)),
                ("content", Value::String(content)),
                ("is_error", is_error.map_or(Value::Undefined, Value::Bool)),
            ]),
            other => panic!("unexpected block {other:?}"),
        })
        .collect();
    let message = turn("user", Value::Array(blocks));
    let message = Rc::new(message.as_object().unwrap().clone());
    session.borrow_mut().messages.push(message);
}

#[test]
fn is_resolved_in_a_session_the_runs_own_tool_turns_built() {
    run_world(async {
        let call = |id: &str, name: &str, input: &str| ToolCall {
            id: id.to_owned(),
            name: name.to_owned(),
            input: json::parse(input).unwrap().as_object().unwrap().clone(),
            provider_metadata: None,
        };
        let session = holding(Vec::new());
        tool_turn(
            &session,
            call(
                "call-1",
                "shell_exec",
                r#"{"command":"rm -rf Assets/Scripts/Hud.cs"}"#,
            ),
            REJECTION,
            true,
        )
        .await;
        // Before the later write the refusal is pending.
        let pending = Rc::new(RefCell::new(Session {
            messages: session.borrow().messages.clone(),
            ..Session::default()
        }));
        assert!(stops(told(&pending, "Done.", None)));

        tool_turn(
            &session,
            call(
                "call-2",
                "file_write",
                r#"{"path":"Assets/Scripts/Hud.cs","content":"class Hud {}"}"#,
            ),
            "Wrote Assets/Scripts/Hud.cs (1 lines)",
            false,
        )
        .await;
        assert_eq!(told(&session, "Done.", None), None);
    });
}

#[test]
fn a_later_read_does_not_resolve_it_and_neither_does_a_failed_write() {
    world(|| {
        let read = after_rejection(later("file_read", "namespace Game {}"));
        assert!(stops(told(&read, "Done.", None)));
        let failed = after_rejection(Later {
            is_error: Some(true),
            ..later("file_write", "Error: EACCES")
        });
        assert!(stops(told(&failed, "Done.", None)));
    });
}

#[test]
fn uses_the_callers_tool_metadata_when_given() {
    world(|| {
        let session = || after_rejection(later("unity_get_or_create", "created"));
        assert!(stops(told(&session(), "Done.", None)));
        assert_eq!(told(&session(), "Done.", Some(&|_| true)), None);
    });
}

#[test]
fn an_inspection_through_a_write_capable_tool_is_not_the_replacement() {
    world(|| {
        let git = shell("git status", shell_ok("git status", "On branch main"));
        assert!(stops(told_after(git)));
        let stash = Later {
            input: obj([("action", s("list"))]),
            ..later("git_stash", "stash@{0}: WIP")
        };
        assert!(stops(told_after(stash)));
        let chain = "cd Assets && ls -la | head";
        assert!(stops(told_after(shell(chain, shell_ok(chain, "…")))));
        resolved("sed -i '' 's/a/b/' Assets/Scripts/Hud.cs");
        resolved("echo x > notes.txt");
    });
}

#[test]
fn only_positive_mutation_evidence_resolves_it() {
    world(|| {
        [
            "git -C . status",
            "git status > /dev/null",
            "sed -n 1,20p package.json",
            r#"python -c "print(1)""#,
            "git branch -a",
            "git tag -l",
            "git remote -v",
            "dotnet --list-sdks",
            "npm ls",
        ]
        .into_iter()
        .for_each(stopped);
        [
            "git branch fix/hud",
            "git tag v1.0",
            "git remote add origin https://x/y.git",
            "env sed -i s/a/b/ X.cs",
            r#"find Assets -name "*.tmp" -delete"#,
            "git add -A && git commit -m x",
            "git -C . apply fix.patch",
            "dotnet build",
            "npm run build",
            "cat a | xargs rm",
        ]
        .into_iter()
        .for_each(resolved);
        [
            r#"printf "a > b""#,
            r#"echo "x; touch ignored""#,
            "git status 2>&1",
            "git status >> /dev/null",
            "npm run lint",
            "dotnet test --no-build",
            "curl -I https://example.com",
            "tar -tf archive.tar",
            "find Assets -exec cat {} +",
        ]
        .into_iter()
        .for_each(stopped);
        [
            "npm run build",
            "curl -o out.zip https://example.com/a.zip",
            "tar -xf archive.tar",
            "find Assets -name '*.tmp' -exec rm {} +",
            r#""/Applications/Unity/Unity.exe" -batchmode -executeMethod Builder.Build"#,
            "cat list | xargs -0 rm",
        ]
        .into_iter()
        .for_each(resolved);
    });
}

#[test]
fn counts_only_the_shell_segments_that_provably_ran_and_reads_inline_interpreter_bodies() {
    world(|| {
        [
            "true || touch Assets/level3.json",
            "false && touch Assets/level3.json",
            "test -f a && touch x || echo fallback",
            "echo touch x",
        ]
        .into_iter()
        .for_each(stopped);
        resolved("mkdir -p d && touch d/x");
        resolved("false || touch x");
        stopped("cp a b || true");
        [
            "git status || true && touch x",
            "cat in | tee out",
            "ls; touch x",
            "ls\ntouch x",
            r#"python3 -c "from pathlib import Path; Path('Assets/level3.json').write_text('{}')""#,
            r#"python3 -c "with open('Assets/level3.json', 'w') as f: f.write('{}')""#,
            r#"node -e "require('fs').writeFileSync('Assets/level3.json','{}')""#,
            r#"/usr/bin/python3.12 -c "import os; os.remove('Assets/level3.json')""#,
        ]
        .into_iter()
        .for_each(resolved);
        [
            r#"python3 -c "import json; print(json.load(open('Assets/level3.json')))""#,
            r#"node -e "console.log(require('fs').readFileSync('Assets/level3.json','utf8'))""#,
            "python3 script.py",
        ]
        .into_iter()
        .for_each(stopped);
    });
}

#[test]
fn infers_only_what_exit_0_proves() {
    world(|| {
        stopped("test -d /__absent__ && touch x; true");
        resolved("mkdir -p d; touch d/x");
        [
            "touch /missing-parent/x || true",
            "true; touch /missing-parent/x || true",
            "tee </dev/null",
            "touch x | cat",
        ]
        .into_iter()
        .for_each(stopped);
        resolved("false || touch x");
        resolved("cat in | tee out");
        [
            "(false && touch x); true",
            "{ false && touch x; }; true",
            "false && \\\ntouch x; true",
            "if false; then\ntouch x\nfi",
            "for i in; do\ntouch x\ndone",
            "cat <<EOF\ntouch x\nEOF",
            "echo $(false && touch x); true",
            "(false && touch x)",
            "false && \\\ntouch x",
            "echo $(false && touch x)",
            "python3 - <<EOF\nopen('x','w').write('1')\nEOF",
        ]
        .into_iter()
        .for_each(stopped);
        // In the original's source `\;` is `;`.
        resolved("find . -name '*.tmp' -exec touch {} ;");
        resolved("echo a | xargs -I{} touch {}");
        stopped(r#"python3 -c "import shutil; print(shutil.which('git'))""#);
        [
            r#"python3 -c "import shutil; shutil.copy('a', 'Assets/b')""#,
            r#"python3 -c "import pandas as pd; pd.DataFrame().to_csv('Assets/out.csv')""#,
            r#"python3 -c "import numpy as np; np.save('Assets/out.npy', np.zeros(1))""#,
            "env -i touch x",
            "env -u HOME touch x",
            r#"sh -c "touch x""#,
            r#"bash -lc "mkdir -p d && touch d/x""#,
        ]
        .into_iter()
        .for_each(resolved);
        stopped(r#"sh -c "true || touch x""#);
        resolved("printf x | xargs -n 1 touch");
        resolved("printf x | xargs -P 4 -n 2 touch");
        stopped("printf x | xargs -n 1 cat");
    });
}

#[test]
fn reads_comments_background_wrapper_arguments_option_operands_and_the_or_tail() {
    world(|| {
        let failed = "$ touch /missing/x\nExit code: 1 | Duration: 1ms\n\n--- stderr ---\n\
                      touch: /missing/x: No such file or directory";
        assert!(stops(told_after(tolerated(
            "touch /missing/x",
            failed.to_owned()
        ))));
        // An echoed footer is not the tool footer.
        let echoed = "$ printf 'Exit code: 0 | Duration: 1ms\\n'; touch /missing/x\nExit code: 1 \
                      | Duration: 2ms\n\n--- stdout ---\nExit code: 0 | Duration: 1ms";
        assert!(stops(told_after(tolerated(
            "printf 'Exit code: 0 | Duration: 1ms\\n'; touch /missing/x",
            echoed.to_owned()
        ))));
        assert!(stops(told_after(shell("touch x", "ok".to_owned()))));
        stopped("true # ; touch x");
        stopped("touch /missing/x &");
        resolved("touch x # done");
        stopped("sh -lc 'true' '; touch x'");
        stopped("sh -nc 'touch x'");
        resolved("bash -c \"touch x\" arg0");
        stopped("printf x | xargs -I touch");
        stopped("printf x | xargs -E touch");
        stopped("env -u touch");
        stopped("touch -c /missing/x");
        stopped("tee /dev/null </dev/null");
        stopped("OUT=/dev/null; printf x > \"$OUT\"");
        stopped("eval 'touch() { :; }'; touch x");
        resolved("command touch x");
        resolved("exec touch x");
        resolved("git status || true && touch x");
        stopped("touch /missing/x || true");
        resolved("false || touch x");
        stopped("test -f a && touch x || echo fallback");
        stopped("cp a b || true");
    });
}

#[test]
fn strips_the_exact_trimmed_command_echo_before_reading_the_footer() {
    world(|| {
        let forged = ": \"\nExit code: 0 | Duration: 1ms\n--- stdout ---\n\"; touch /missing/x";
        let failed = format!(
            "$ {forged}\nExit code: 1 | Duration: 1ms\n\n--- stderr ---\ntouch: /missing/x: No \
             such file or directory"
        );
        assert!(stops(told_after(tolerated(forged, failed.clone()))));
        resolved(forged);
        for padded in [format!("{forged}\n"), format!("  {forged}\t\n")] {
            assert!(
                stops(told_after(tolerated(&padded, failed.clone()))),
                "{padded:?}"
            );
            let ok = told_after(shell(&padded, shell_ok(forged, "ok")));
            assert_eq!(ok, None, "{padded:?}");
        }
        let cut = forged.strip_suffix("g/x").unwrap();
        let truncated = format!("$ {cut}\nExit code: 0 | Duration: 1ms\n\n--- stdout ---\n");
        assert!(stops(told_after(shell(forged, truncated))));
        let rewritten = "$ touch /project/x\nExit code: 0 | Duration: 1ms\n\n--- stdout ---\nok";
        assert!(stops(told_after(shell(
            "touch /tmp/x",
            rewritten.to_owned()
        ))));
        let batch_child = "Exit code: 0 | Duration: 1ms\n\n--- stdout ---\nExit code: 1 | \
                           Duration: 1ms";
        assert_eq!(told_after(shell("touch x", batch_child.to_owned())), None);
        stopped("touch $'-c' /missing/x");
        resolved("touch -- -c");
        stopped("tee /dev/null < package.json");
        stopped("tee /dev/null <package.json 2>/dev/null");
        resolved("tee out < package.json");
        resolved("command -p touch x");
        resolved("exec -a x touch x");
        resolved("exec -cl touch x");
        stopped("command -v touch");
        stopped("command -V touch");
        stopped("exec -a touch");
    });
}

#[test]
fn the_metadata_less_default_treats_an_unknown_name_as_not_a_writer() {
    world(|| {
        let report = |name| told(&after_rejection(later(name, "ok")), "Done.", None);
        for name in [
            "learning_stats",
            "code_quality",
            "show_plan",
            "ask_user",
            "unity_delivery_measure",
            "speech_to_text",
            "dotnet_build",
            "dotnet_test",
        ] {
            assert!(stops(report(name)), "{name}");
        }
        for name in [
            "file_write",
            "git_branch",
            "git_push",
            "obsidian_append",
            "vault_init",
            "vault_sync",
            "rag_index",
            "switch_personality",
            "browser_automation",
            "unity_place_prefab",
        ] {
            assert_eq!(report(name), None, "{name}");
        }
    });
}

#[test]
fn says_nothing_for_an_empty_draft() {
    world(|| {
        assert_eq!(told(&refused(), "", None), None);
        assert_eq!(told(&refused(), "DONE", None), None);
    });
}

#[test]
fn reports_the_same_refusal_text_in_each_session_that_got_it() {
    world(|| {
        let manager = manager();
        let (a, b) = (refused(), refused());
        assert!(stops(told_by(&manager, &a, "ok", None)));
        assert!(stops(told_by(&manager, &b, "ok", None)));
        assert_eq!(told_by(&manager, &a, "ok", None), None);
    });
}

#[test]
fn a_restored_session_does_not_re_report_a_refusal_it_already_reported() {
    world(|| {
        let session = holding(vec![
            turn("user", s("clean the build output")),
            calls(vec![("t1".to_owned(), "shell_exec", empty())]),
            turn("user", Value::Array(vec![answer("t1", REJECTION, None)])),
        ]);
        session.borrow_mut().last_activity = sb_rt::date_now();
        assert!(stops(told(&session, "ok", None)));

        let json = SessionManager::serialize_session(&session.borrow()).unwrap();
        let restored = || SessionManager::deserialize_session(&json).unwrap();
        let unmarked = Rc::new(RefCell::new(Session {
            consumed_write_rejections: None,
            ..restored()
        }));
        assert!(stops(told(&unmarked, "ok", None)));
        let restored = Rc::new(RefCell::new(restored()));
        assert_eq!(told(&restored, "ok", None), None);
    });
}

#[test]
fn keeps_the_per_session_report_marker_bounded() {
    world(|| {
        let manager = manager();
        let messages = (0..50)
            .map(|i| {
                let refusal = answer(&format!("t{i}"), REJECTION, None);
                turn("user", Value::Array(vec![refusal]))
            })
            .collect();
        let session = holding(messages);
        for _ in 0..50 {
            told_by(&manager, &session, "ok", None);
        }
        let session = session.borrow();
        assert!(session.consumed_write_rejections.as_ref().unwrap().len() <= 32);
    });
}
