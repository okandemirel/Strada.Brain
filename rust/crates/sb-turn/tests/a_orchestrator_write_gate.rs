//! `src/agents/orchestrator-write-gate.test.ts`.

#![allow(clippy::unwrap_used)]

mod a_common;

use std::rc::Rc;

use a_common::*;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, IChannelInteractive};
use sb_contracts::channels::channel_interface::Channel;
use sb_js::JsString;
use sb_turn::agents::orchestrator_write_gate::*;

#[derive(Default)]
struct Interactive {
    asked: Calls<ConfirmationRequest>,
    silent: bool,
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Interactive {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.asked.borrow_mut().push(req);
        if self.silent {
            std::future::pending::<()>().await;
        }
        Ok(js("Yes"))
    }
}

impl Channel for Interactive {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

async fn ask(channel: &Rc<Interactive>, tool: &str, input: &str) -> WriteConfirmationOutcome {
    request_write_confirmation(
        Rc::clone(channel) as Rc<dyn Channel>,
        "chat",
        Some("user"),
        tool,
        &sb_js::json::Value::Object(object(input)),
        None,
        ConfirmationWait {
            signal: None,
            why: None,
        },
    )
    .await
    .unwrap()
}

/// The question and the details of the first request.
fn request(channel: &Interactive) -> (String, String) {
    let asked = channel.asked.borrow();
    let first = &asked[0];
    (
        first.question.to_string_lossy(),
        first
            .details
            .clone()
            .unwrap()
            .as_str()
            .unwrap()
            .to_string_lossy(),
    )
}

#[test]
fn names_the_branch_and_the_remote_in_the_question_and_the_details() {
    run(async {
        let channel = Rc::new(Interactive::default());

        let outcome = ask(
            &channel,
            "git_push",
            r#"{"remote":"upstream","branch":"feature/login","set_upstream":true}"#,
        )
        .await;

        assert_eq!(outcome, WriteConfirmationOutcome::Approved);
        let (question, details) = request(&channel);
        assert!(question.contains("feature/login"));
        assert!(question.contains("upstream"));
        assert!(details.contains("feature/login"));
        assert!(details.contains("to upstream"));
        assert!(details.contains("set it as upstream"));
    });
}

#[test]
fn says_the_current_branch_and_the_default_remote_when_neither_is_given() {
    run(async {
        let channel = Rc::new(Interactive::default());

        ask(&channel, "git_push", "{}").await;

        let (question, _) = request(&channel);
        assert!(question.contains("current branch"));
        assert!(question.contains("origin"));
    });
}

#[test]
fn names_each_operations_command_or_path_not_only_the_tool_counts() {
    run(async {
        let channel = Rc::new(Interactive::default());

        ask(
            &channel,
            "batch_execute",
            r#"{"operations":[
                {"tool":"shell_exec","input":{"command":"rm -rf Assets/Art"}},
                {"tool":"file_write","input":{"path":"Assets/Scripts/Player.cs","content":"class Player {}"}},
                {"tool":"file_rename","input":{"old_path":"Assets/A.cs","new_path":"Assets/B.cs"}}
            ]}"#,
        )
        .await;

        let (question, details) = request(&channel);
        assert!(question.contains("3 operations"));
        assert!(details.contains("shell_exec: rm -rf Assets/Art"));
        assert!(details.contains("file_write: Assets/Scripts/Player.cs"));
        assert!(details.contains("file_rename: Assets/A.cs \u{2192} Assets/B.cs"));
        assert!(!details.contains("class Player"));
    });
}

#[test]
fn caps_the_list_and_the_length_of_each_target() {
    run(async {
        let channel = Rc::new(Interactive::default());
        let operations: Vec<String> = (0..25)
            .map(|i| {
                format!(
                    r#"{{"tool":"file_write","input":{{"path":"Assets/{}File{i}.cs"}}}}"#,
                    "deep/".repeat(40)
                )
            })
            .collect();

        ask(
            &channel,
            "batch_execute",
            &format!(r#"{{"operations":[{}]}}"#, operations.join(",")),
        )
        .await;

        let (_, details) = request(&channel);
        assert_eq!(
            details
                .split('\n')
                .filter(|line| line.starts_with("- file_write"))
                .count(),
            10
        );
        assert!(details.contains("\u{2026}and 15 more"));
        assert!(details.encode_utf16().count() < 2_000);
    });
}

#[test]
fn gives_up_after_the_wait_limit_and_reports_nobody_answered() {
    run(async {
        sb_rt::use_virtual_time();
        let started = sb_rt::date_now();
        let channel = Rc::new(Interactive {
            silent: true,
            ..Interactive::default()
        });

        let outcome = ask(&channel, "git_push", "{}").await;

        assert_eq!(outcome, WriteConfirmationOutcome::Unavailable);
        assert_eq!(sb_rt::date_now() - started, CONFIRMATION_WAIT_LIMIT_MS);
    });
}
