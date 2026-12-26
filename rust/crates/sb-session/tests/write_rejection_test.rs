//! Reporting a refused write once, and what counts as the write that replaced it.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::Value;
use sb_session::agents::orchestrator_session_manager::{Session, SessionManager, SessionRef};
use support::{deps, manager, message, object, parse};

const REJECTION: &str = "Self-managed write review rejected (background mode) for 'shell_exec': shell command looks destructive. Choose a safer bounded operation and continue.";

/// A manager lives inside a run.
fn world(body: impl FnOnce() + 'static) {
    sb_rt::run(async move { body() }).expect("the run");
}

fn s(text: &str) -> Value {
    Value::from(text)
}

fn told(
    session: &SessionRef,
    draft: &str,
    writes: Option<&dyn Fn(&str) -> bool>,
) -> Option<String> {
    manager(deps())
        .get_pending_self_managed_write_rejection_visible_text(session, Some(&draft.into()), writes)
        .expect("an answer")
        .map(|t| t.to_string_lossy())
}

fn holding(messages: Vec<Value>) -> SessionRef {
    Rc::new(RefCell::new(Session {
        messages: messages.iter().map(message).collect(),
        ..Session::default()
    }))
}

fn turn(role: &str, content: Value) -> Value {
    object(vec![("role", Some(s(role))), ("content", Some(content))])
}

fn answer(id: &str, content: &str, is_error: Option<bool>) -> Value {
    object(vec![
        ("type", Some(s("tool_result"))),
        ("tool_use_id", Some(s(id))),
        ("content", Some(s(content))),
        ("is_error", is_error.map(Value::Bool)),
    ])
}

fn calling(id: &str, name: &str, input: Value) -> Value {
    let call = object(vec![
        ("id", Some(s(id))),
        ("name", Some(s(name))),
        ("input", Some(input)),
    ]);
    object(vec![
        ("role", Some(s("assistant"))),
        ("content", Some(s(""))),
        ("tool_calls", Some(Value::Array(vec![call]))),
    ])
}

fn refused() -> SessionRef {
    holding(vec![turn(
        "user",
        Value::Array(vec![answer("t1", REJECTION, None)]),
    )])
}

/// A refused shell write, then one later call and its answer.
fn after_rejection(name: &str, content: &str, is_error: Option<bool>, input: Value) -> SessionRef {
    let first = answer("t1", REJECTION, Some(true));
    holding(vec![
        calling("t1", "shell_exec", parse("{}")),
        turn("user", Value::Array(vec![first])),
        calling("t2", name, input),
        turn("user", Value::Array(vec![answer("t2", content, is_error)])),
    ])
}

fn command(text: &str) -> Value {
    object(vec![("command", Some(s(text)))])
}

/// What `shell_exec` returns for a command that exited 0.
fn shell_ok(command: &str) -> String {
    format!("$ {command}\nExit code: 0 | Duration: 1ms\n\n--- stdout ---\nok")
}

/// Whether the refusal is still reported after a shell call with this answer.
fn still_stopped(asked: &str, content: &str, is_error: Option<bool>) -> bool {
    let session = after_rejection("shell_exec", content, is_error, command(asked));
    match told(&session, "Done.", Some(&|_| true)) {
        Some(text) => {
            assert!(text.contains("Execution stopped"), "{text}");
            true
        }
        None => false,
    }
}

fn stopped(commands: &[&str]) {
    for one in commands {
        assert!(still_stopped(one, &shell_ok(one), None), "{one}");
    }
}

fn resolved(commands: &[&str]) {
    for one in commands {
        assert!(!still_stopped(one, &shell_ok(one), None), "{one}");
    }
}

#[test]
fn reports_it_once() {
    world(|| {
        let session = refused();
        assert!(
            told(&session, "ok", None)
                .unwrap()
                .contains("Execution stopped")
        );
        assert_eq!(told(&session, "ok", None), None);
    });
}

#[test]
fn tells_the_run_what_it_can_do() {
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
fn a_later_successful_write_resolves_it() {
    world(|| {
        let wrote = "Wrote Assets/Scripts/Hud.cs (42 lines)";
        let session = after_rejection("file_write", wrote, None, parse("{}"));
        assert_eq!(told(&session, "Done.", None), None);
    });
}

#[test]
fn a_later_read_or_a_failed_write_does_not() {
    world(|| {
        let read = after_rejection("file_read", "namespace Game {}", None, parse("{}"));
        assert!(
            told(&read, "Done.", None)
                .unwrap()
                .contains("Execution stopped")
        );
        let failed = after_rejection("file_write", "Error: EACCES", Some(true), parse("{}"));
        assert!(
            told(&failed, "Done.", None)
                .unwrap()
                .contains("Execution stopped")
        );
    });
}

#[test]
fn uses_the_callers_tool_metadata() {
    world(|| {
        let later = || after_rejection("unity_get_or_create", "created", None, parse("{}"));
        assert!(
            told(&later(), "Done.", None)
                .unwrap()
                .contains("Execution stopped")
        );
        let asked = RefCell::new(Vec::new());
        let writes = |name: &str| {
            asked.borrow_mut().push(name.to_owned());
            true
        };
        assert_eq!(told(&later(), "Done.", Some(&writes)), None);
        assert_eq!(*asked.borrow(), ["unity_get_or_create"]);
    });
}

#[test]
fn an_inspection_through_a_write_capable_tool_is_not_the_replacement() {
    world(|| {
        stopped(&["git status", "cd Assets && ls -la | head"]);
        let input = parse(r#"{"action":"list"}"#);
        let stash = after_rejection("git_stash", "stash@{0}: WIP", None, input);
        let text = told(&stash, "Done.", Some(&|_| true)).unwrap();
        assert!(text.contains("Execution stopped"));
        resolved(&[
            "sed -i '' 's/a/b/' Assets/Scripts/Hud.cs",
            "echo x > notes.txt",
        ]);
    });
}

#[test]
fn only_positive_mutation_evidence_resolves_it() {
    world(|| {
        stopped(&[
            "git -C . status",
            "git status > /dev/null",
            "sed -n 1,20p package.json",
            r#"python -c "print(1)""#,
            "git branch -a",
            "git tag -l",
            "git remote -v",
            "dotnet --list-sdks",
            "npm ls",
            r#"printf "a > b""#,
            r#"echo "x; touch ignored""#,
            "git status 2>&1",
            "git status >> /dev/null",
            "npm run lint",
            "dotnet test --no-build",
            "curl -I https://example.com",
            "tar -tf archive.tar",
            "find Assets -exec cat {} +",
        ]);
        resolved(&[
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
            "npm run build",
            "curl -o out.zip https://example.com/a.zip",
            "tar -xf archive.tar",
            "find Assets -name '*.tmp' -exec rm {} +",
            r#""/Applications/Unity/Unity.exe" -batchmode -executeMethod Builder.Build"#,
            "cat list | xargs -0 rm",
        ]);
    });
}

#[test]
fn counts_only_the_segments_that_provably_ran() {
    world(|| {
        stopped(&[
            "true || touch Assets/level3.json",
            "false && touch Assets/level3.json",
            "test -f a && touch x || echo fallback",
            "echo touch x",
            "cp a b || true",
            r#"python3 -c "import json; print(json.load(open('Assets/level3.json')))""#,
            r#"node -e "console.log(require('fs').readFileSync('Assets/level3.json','utf8'))""#,
            "python3 script.py",
        ]);
        resolved(&[
            "mkdir -p d && touch d/x",
            "false || touch x",
            "git status || true && touch x",
            "cat in | tee out",
            "ls; touch x",
            "ls\ntouch x",
            r#"python3 -c "from pathlib import Path; Path('Assets/level3.json').write_text('{}')""#,
            r#"python3 -c "with open('Assets/level3.json', 'w') as f: f.write('{}')""#,
            r#"node -e "require('fs').writeFileSync('Assets/level3.json','{}')""#,
            r#"/usr/bin/python3.12 -c "import os; os.remove('Assets/level3.json')""#,
        ]);
    });
}

#[test]
fn infers_only_what_exit_0_proves() {
    world(|| {
        stopped(&[
            "test -d /__absent__ && touch x; true",
            "touch /missing-parent/x || true",
            "true; touch /missing-parent/x || true",
            "tee </dev/null",
            "touch x | cat",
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
            r#"python3 -c "import shutil; print(shutil.which('git'))""#,
            r#"sh -c "true || touch x""#,
            "printf x | xargs -n 1 cat",
        ]);
        resolved(&[
            "mkdir -p d; touch d/x",
            "false || touch x",
            "cat in | tee out",
            "find . -name '*.tmp' -exec touch {} ;",
            "echo a | xargs -I{} touch {}",
            r#"python3 -c "import shutil; shutil.copy('a', 'Assets/b')""#,
            r#"python3 -c "import pandas as pd; pd.DataFrame().to_csv('Assets/out.csv')""#,
            r#"python3 -c "import numpy as np; np.save('Assets/out.npy', np.zeros(1))""#,
            "env -i touch x",
            "env -u HOME touch x",
            r#"sh -c "touch x""#,
            r#"bash -lc "mkdir -p d && touch d/x""#,
            "printf x | xargs -n 1 touch",
            "printf x | xargs -P 4 -n 2 touch",
        ]);
    });
}

#[test]
fn reads_comments_background_wrappers_and_the_or_tail() {
    world(|| {
        stopped(&[
            "true # ; touch x",
            "touch /missing/x &",
            "sh -lc 'true' '; touch x'",
            "sh -nc 'touch x'",
            "printf x | xargs -I touch",
            "printf x | xargs -E touch",
            "env -u touch",
            "touch -c /missing/x",
            "tee /dev/null </dev/null",
            r#"OUT=/dev/null; printf x > "$OUT""#,
            "eval 'touch() { :; }'; touch x",
            "touch /missing/x || true",
            "test -f a && touch x || echo fallback",
            "cp a b || true",
        ]);
        resolved(&[
            "touch x # done",
            r#"bash -c "touch x" arg0"#,
            "command touch x",
            "exec touch x",
            "git status || true && touch x",
            "false || touch x",
        ]);
    });
}

#[test]
fn reads_quoting_redirections_and_wrapper_options() {
    world(|| {
        stopped(&[
            "touch $'-c' /missing/x",
            "tee /dev/null < package.json",
            "tee /dev/null <package.json 2>/dev/null",
            "command -v touch",
            "command -V touch",
            "exec -a touch",
        ]);
        resolved(&[
            "touch -- -c",
            "tee out < package.json",
            "command -p touch x",
            "exec -a x touch x",
            "exec -cl touch x",
        ]);
    });
}

#[test]
fn an_answer_that_is_no_error_is_not_exit_0() {
    world(|| {
        let failed = "$ touch /missing/x\nExit code: 1 | Duration: 1ms\n\n--- stderr ---\ntouch: /missing/x: No such file or directory";
        assert!(still_stopped("touch /missing/x", failed, Some(false)));
        // A footer the command or its output echoes is not the tool's.
        let asked = r"printf 'Exit code: 0 | Duration: 1ms\n'; touch /missing/x";
        let echoed = format!(
            "$ {asked}\nExit code: 1 | Duration: 2ms\n\n--- stdout ---\nExit code: 0 | Duration: 1ms"
        );
        assert!(still_stopped(asked, &echoed, Some(false)));
        assert!(still_stopped("touch x", "ok", None));
    });
}

#[test]
fn strips_the_exact_trimmed_echo_before_reading_the_footer() {
    world(|| {
        let forged = ": \"\nExit code: 0 | Duration: 1ms\n--- stdout ---\n\"; touch /missing/x";
        let failed = format!(
            "$ {forged}\nExit code: 1 | Duration: 1ms\n\n--- stderr ---\ntouch: /missing/x: No such file or directory"
        );
        for asked in [
            forged.to_owned(),
            format!("{forged}\n"),
            format!("  {forged}\t\n"),
        ] {
            assert!(still_stopped(&asked, &failed, Some(false)), "{asked:?}");
            assert!(!still_stopped(&asked, &shell_ok(forged), None), "{asked:?}");
        }
        // An echo that is not the command proves nothing.
        let cut = forged.strip_suffix("g/x").expect("the end");
        let truncated = format!("$ {cut}\nExit code: 0 | Duration: 1ms\n\n--- stdout ---\n");
        assert!(still_stopped(forged, &truncated, None));
        let rewritten = shell_ok("touch /project/x");
        assert!(still_stopped("touch /tmp/x", &rewritten, None));
        // Without any echo the last footer before the first marker counts.
        let child = "Exit code: 0 | Duration: 1ms\n\n--- stdout ---\nExit code: 1 | Duration: 1ms";
        assert!(!still_stopped("touch x", child, None));
    });
}

#[test]
fn an_unknown_name_is_not_a_writer() {
    world(|| {
        let after = |name| {
            told(
                &after_rejection(name, "ok", None, parse("{}")),
                "Done.",
                None,
            )
        };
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
            assert!(after(name).expect(name).contains("Execution stopped"));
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
            assert_eq!(after(name), None, "{name}");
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
fn reports_the_same_refusal_in_each_session_that_got_it() {
    world(|| {
        let sm = manager(deps());
        let (a, b) = (refused(), refused());
        let told = |session: &SessionRef| {
            sm.get_pending_self_managed_write_rejection_visible_text(
                session,
                Some(&"ok".into()),
                None,
            )
            .unwrap()
            .map(|t: JsString| t.to_string_lossy())
        };
        assert!(told(&a).unwrap().contains("Execution stopped"));
        assert!(told(&b).unwrap().contains("Execution stopped"));
        assert_eq!(told(&a), None);
    });
}

#[test]
fn a_restored_session_does_not_report_again() {
    world(|| {
        let session = holding(vec![
            turn("user", s("clean the build output")),
            calling("t1", "shell_exec", parse("{}")),
            turn("user", Value::Array(vec![answer("t1", REJECTION, None)])),
        ]);
        session.borrow_mut().last_activity = sb_rt::date_now();
        assert!(
            told(&session, "ok", None)
                .unwrap()
                .contains("Execution stopped")
        );

        let json = SessionManager::serialize_session(&session.borrow()).unwrap();
        let restored = || SessionManager::deserialize_session(&json).expect("restored");
        // The refusal is still in the history: only the marker keeps it quiet.
        let unmarked = Session {
            consumed_write_rejections: None,
            ..restored()
        };
        let unmarked = Rc::new(RefCell::new(unmarked));
        assert!(
            told(&unmarked, "ok", None)
                .unwrap()
                .contains("Execution stopped")
        );
        assert_eq!(told(&Rc::new(RefCell::new(restored())), "ok", None), None);
    });
}

#[test]
fn keeps_the_marker_bounded() {
    world(|| {
        let refusals = (0..50).map(|i| {
            let refusal = answer(&format!("t{i}"), REJECTION, None);
            turn("user", Value::Array(vec![refusal]))
        });
        let session = holding(refusals.collect());
        for _ in 0..50 {
            told(&session, "ok", None);
        }
        let session = session.borrow();
        assert!(session.consumed_write_rejections.as_ref().unwrap().len() <= 32);
    });
}

#[test]
fn a_failure_notice_is_not_the_users_last_message() {
    world(|| {
        let session = holding(vec![
            turn("user", s("rename the player controller")),
            turn(
                "user",
                s(
                    "[System: The AI provider (claude) failed to respond. Error: timeout. Adapt your approach and continue.]",
                ),
            ),
        ]);
        let said = manager(deps()).extract_last_user_message(&session).unwrap();
        assert_eq!(said, "rename the player controller");
    });
}
