//! `skills/bundled/github-utils/github-utils.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod ext2;

use std::cell::RefCell;
use std::rc::Rc;

use ext2::{call, named, on_runtime, strings_input};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_extensions::skills::bundled::github_utils::{ExecFile, tools};
use sb_js::JsString;
use sb_proc::utils::execFileNoThrow::ExecFileResult;
use sb_rt::Task;

/// `(command, args, timeoutMs, cwd)`.
type Ran = (String, Vec<String>, f64, Option<String>);

/// The mocked `execFileNoThrow`.
#[derive(Clone)]
struct Mock {
    calls: Rc<RefCell<Vec<Ran>>>,
    exec: ExecFile,
}

impl Mock {
    fn answering(exit_code: i32, stdout: &str, stderr: &str) -> Self {
        let result = ExecFileResult {
            exit_code,
            stdout: JsString::from(stdout),
            stderr: JsString::from(stderr),
            timed_out: None,
        };
        let calls = Rc::new(RefCell::new(Vec::new()));
        let seen = calls.clone();
        let exec: ExecFile = Rc::new(move |command, args, timeout_ms, cwd| {
            seen.borrow_mut().push((
                command.to_owned(),
                args.to_vec(),
                timeout_ms,
                cwd.map(str::to_owned),
            ));
            let task = Task::pending();
            task.settle(Ok(result.clone()));
            task
        });
        Mock { calls, exec }
    }

    fn tool(&self, name: &str) -> Rc<dyn ITool> {
        named(tools(&self.exec), name)
    }

    async fn run(&self, name: &str, args: Option<&str>, project: &str) -> (String, bool) {
        let input: Vec<(&str, &str)> = args.map(|a| ("args", a)).into_iter().collect();
        let context = ToolContext {
            project_path: project.to_owned(),
            ..ToolContext::default()
        };
        call(&self.tool(name), strings_input(&input), context).await
    }

    fn argv(&self) -> Vec<String> {
        self.calls.borrow()[0].1.clone()
    }

    /// The only call was `gh` with `args`, 15 s, and no folder.
    fn assert_ran(&self, args: &[&str]) {
        let expected = (
            "gh".to_owned(),
            args.iter().map(|a| (*a).to_owned()).collect(),
            15_000.0,
            None,
        );
        assert_eq!(*self.calls.borrow(), [expected]);
    }
}

#[test]
fn returns_gh_pr_status_output_on_success() {
    on_runtime(async {
        let mock = Mock::answering(0, "Current branch\n  #42 My PR [OPEN]\n", "");
        let (content, _) = mock.run("gh_pr_status", None, "").await;
        assert!(content.contains("#42 My PR"));
        mock.assert_ran(&["pr", "status"]);
    });
}

#[test]
fn pr_status_passes_extra_args_when_provided() {
    on_runtime(async {
        let mock = Mock::answering(0, "ok", "");
        mock.run("gh_pr_status", Some("--json state"), "").await;
        mock.assert_ran(&["pr", "status", "--json=state"]);
    });
}

#[test]
fn pr_status_returns_error_message_on_non_zero_exit() {
    on_runtime(async {
        let mock = Mock::answering(1, "", "not a git repo");
        let (content, error) = mock.run("gh_pr_status", None, "").await;
        assert!(content.contains("failed") && error && content.contains("not a git repo"));
    });
}

#[test]
fn returns_issue_list_on_success() {
    on_runtime(async {
        let mock = Mock::answering(0, "#1\tBug report\tOPEN\n#2\tFeature request\tOPEN\n", "");
        let (content, _) = mock.run("gh_issue_list", None, "").await;
        assert!(content.contains("Bug report"));
        mock.assert_ran(&["issue", "list", "--limit", "10"]);
    });
}

#[test]
fn returns_fallback_text_when_no_issues_exist() {
    on_runtime(async {
        let mock = Mock::answering(0, "", "");
        assert_eq!(
            mock.run("gh_issue_list", None, "").await.0,
            "No open issues."
        );
    });
}

#[test]
fn issue_list_passes_extra_args_when_provided() {
    on_runtime(async {
        let mock = Mock::answering(0, "ok", "");
        mock.run("gh_issue_list", Some("--label bug"), "").await;
        mock.assert_ran(&["issue", "list", "--limit", "10", "--label=bug"]);
    });
}

#[test]
fn issue_list_returns_error_message_on_non_zero_exit() {
    on_runtime(async {
        let mock = Mock::answering(1, "", "auth required");
        let (content, error) = mock.run("gh_issue_list", None, "").await;
        assert!(content.contains("failed") && error && content.contains("auth required"));
    });
}

#[test]
fn returns_repo_info_on_success() {
    on_runtime(async {
        let mock = Mock::answering(0, "owner/repo\nA great repository\n", "");
        let (content, _) = mock.run("gh_repo_view", None, "").await;
        assert!(content.contains("owner/repo"));
        mock.assert_ran(&["repo", "view"]);
    });
}

#[test]
fn repo_view_passes_extra_args_when_provided() {
    on_runtime(async {
        let mock = Mock::answering(0, "ok", "");
        mock.run("gh_repo_view", Some("--json name"), "").await;
        mock.assert_ran(&["repo", "view", "--json=name"]);
    });
}

#[test]
fn repo_view_returns_error_message_on_non_zero_exit() {
    on_runtime(async {
        let mock = Mock::answering(128, "", "fatal: not a git repo");
        let (content, error) = mock.run("gh_repo_view", None, "").await;
        assert!(content.contains("failed") && error && content.contains("exit 128"));
    });
}

#[test]
fn runs_gh_in_the_project_directory() {
    on_runtime(async {
        let mock = Mock::answering(0, "ok", "");
        for name in ["gh_pr_status", "gh_issue_list", "gh_repo_view"] {
            mock.run(name, None, "/work/game").await;
        }
        let calls = mock.calls.borrow();
        assert_eq!(calls.len(), tools(&mock.exec).len());
        assert!(calls.iter().all(|c| c.3.as_deref() == Some("/work/game")));
    });
}

#[test]
fn refuses_args_without_running_gh() {
    on_runtime(async {
        for (name, args) in [
            ("gh_repo_view", "-R other-org/private-repo"),
            ("gh_repo_view", "--repo=other-org/private-repo"),
            ("gh_repo_view", "other-org/private-repo"),
            ("gh_repo_view", "--web"),
            ("gh_issue_list", "--repo other-org/private-repo"),
            ("gh_issue_list", "-w"),
            ("gh_pr_status", "-R other-org/private-repo"),
            ("gh_issue_list", "--label"),
            ("gh_issue_list", "--search \"unterminated"),
            ("gh_pr_status", "--conflict-status=yes"),
        ] {
            let mock = Mock::answering(0, "ok", "");
            let (_, error) = mock.run(name, Some(args), "/work/game").await;
            assert!(error, "{name} {args}");
            assert!(mock.calls.borrow().is_empty(), "{name} {args}");
        }
    });
}

#[test]
fn passes_allowed_args() {
    on_runtime(async {
        for (name, args, expected) in [
            (
                "gh_issue_list",
                "-L 5 --state closed",
                &["--limit=5", "--state=closed"][..],
            ),
            (
                "gh_issue_list",
                "--search \"is:open label:bug\"",
                &["--search=is:open label:bug"],
            ),
            ("gh_issue_list", "--label=-R", &["--label=-R"]),
            (
                "gh_issue_list",
                "--label='needs review'",
                &["--label=needs review"],
            ),
            (
                "gh_pr_status",
                "-c --json state",
                &["--conflict-status", "--json=state"],
            ),
            (
                "gh_repo_view",
                "-b main --jq .name",
                &["--branch=main", "--jq=.name"],
            ),
        ] {
            let mock = Mock::answering(0, "ok", "");
            mock.run(name, Some(args), "/work/game").await;
            let argv = mock.argv();
            assert_eq!(
                argv[argv.len() - expected.len()..],
                *expected,
                "{name} {args}"
            );
        }
    });
}
