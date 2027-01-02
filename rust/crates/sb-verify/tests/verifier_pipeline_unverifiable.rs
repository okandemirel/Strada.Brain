//! `src/agents/autonomy/verifier-pipeline-unverifiable.test.ts`.
//!
//! The counts of `recentFailureRetries`, which the port does not carry, are read from the
//! kinds of the answers.

#![allow(clippy::unwrap_used)]

mod review_common;
// Unused where another crate runs these cases: `crate::the_loop` is its own there.
#[allow(dead_code)]
#[path = "unverifiable_stand_in/mod.rs"]
mod the_loop;
mod unverifiable_common;

use std::path::Path;

use sb_values::supervisor::supervisor_feedback::SupervisorFeedbackLanguage;
use sb_verify::agents::autonomy::completion_review_answers::{
    AnswerKind, FailureAnswer, file_on_path,
};
use sb_verify::agents::autonomy::node_tool_offer::NODE_SCOPE_MARKER;
use sb_verify::agents::autonomy::verifier_pipeline_project_checks::*;
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::*;
use unverifiable_common::*;

const CLAIM_ASK: &str =
    "[NO VERIFICATION TOOL] Your report says a check passed, but no check ran in this run.";

/// The notice for a failed write under `README.md` answered by name, with `FILES` and `DIRS`
/// masked as digits.
const NOTICE_HEAD: &str = "Not verified: file_write README.md/lantern.txt failed (Error: could not write file (E*)): README.md is a file, so that path cannot exist. Then file_write wrote notes/lantern.txt, the same file name in another directory. Nothing here could check the result: none of the 7 available tools runs";

fn full_notice(files: usize, dirs: usize) -> String {
    format!(
        "{NOTICE_HEAD} a build or a test, and the project holds nothing a check could run on: its {files} files, in {dirs} directories, are all .md or .txt files (the whole tree was read, up to 20000 entries and 12 levels deep)."
    )
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|&s| s.to_owned()).collect()
}

fn failures(
    plan: &sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelinePlan,
) -> Vec<String> {
    plan.evidence
        .recent_failures
        .iter()
        .map(|f| f.to_string_lossy())
        .collect()
}

/// The gate stands, and it is the ordinary one.
fn ordinary_gate(plan: &sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelinePlan) {
    assert!(gate(plan).contains(TARGETED));
    assert!(!gate(plan).contains(NO_VERIFICATION_TOOL));
}

mod a_re_run_failure_in_a_run_whose_registry_holds_no_check_tool {
    use super::*;

    #[test]
    fn opens_on_a_draft_that_only_says_what_it_did() {
        let sandbox = Sandbox::new();
        let plan = Run::new(&sandbox, DONE).plan();

        assert_eq!(decision(&plan), "approve");
        assert_eq!(plan.gate, None);
        assert_eq!(opens(&plan), Some(true));
        assert_eq!(masked(&notice(&plan)), full_notice(2, 2));
        assert!(check(&plan, "targeted-repro").is_none());
        assert!(check(&plan, "unverified-failure").is_none());
    }

    #[test]
    fn puts_the_whole_decision_table_in_the_evidence() {
        let sandbox = Sandbox::new();
        let plan = Run::new(&sandbox, DONE).plan();
        let inputs = &plan.evidence.unverifiable_decision.as_ref().unwrap().inputs;

        let names: Vec<&str> = inputs.iter().map(|r| r.input).collect();
        assert_eq!(
            names,
            [
                ROW_OFFER,
                ROW_PROJECT,
                ROW_RAN,
                ROW_ANSWERED,
                ROW_LOG,
                ROW_FAILED,
                ROW_CLAIM
            ]
        );
        for row in inputs {
            assert_ne!(row.source, "", "{}", row.input);
            assert_ne!(row.value, "", "{}", row.input);
            assert_ne!(row.when_unknown, "", "{}", row.input);
        }
        let effects: Vec<&str> = inputs.iter().take(6).map(|r| r.effect.as_str()).collect();
        assert_eq!(effects, ["allows"; 6]);
        assert_eq!(inputs[6].effect.as_str(), "no effect");
    }

    #[test]
    fn opens_the_same_way_when_the_draft_says_it_is_not_verified() {
        let sandbox = Sandbox::new();
        let plan = Run::new(&sandbox, NOT_VERIFIED).plan();

        assert_eq!(plan.gate, None);
        assert_eq!(decision(&plan), "approve");
        let record = tooling(&plan);
        assert_eq!(record.offered, NO_CHECK_TOOLS.len());
        assert!(record.check_tools.is_empty());
        let checks = scan(&plan);
        assert_eq!(checks.root, sandbox.project);
        assert!(checks.directories_read > 0 && checks.files_read > 0);
        assert_eq!(checks.limits, SCAN_LIMITS);
        let mut skipped = strings(SKIPPED_DIRS);
        skipped.extend(strings(&[
            ".strada/ at the root",
            ".strada-lease-owner.json at the root",
            ".strada-lease-seed.json at the root",
        ]));
        assert_eq!(strings(NOT_ENTERED), skipped);
        assert!(checks.not_entered.is_empty());
        for manifest in [
            "package.json (test/build/check/lint scripts)",
            "Makefile (test/build/check targets)",
            "pyproject.toml",
            "go.mod",
        ] {
            assert!(looked().iter().any(|l| l == manifest), "{manifest}");
        }
        assert!(checks.found.is_empty());
        assert!(!inert_kinds().is_empty());
        assert_eq!(checks.kinds_seen, [".md", ".txt"]);
        assert!(checks.other_files.is_empty());
        assert!(checks.other_writes.is_empty());
        assert_eq!(record.tree_read, Some(ToolsRootSource::ProjectRoot));
        assert!(record.pathless_writers.is_empty());
        assert_eq!(record.copied_from, None);

        let failure = check(&plan, "unverifiable-failure").unwrap();
        assert_eq!(failure.status.as_str(), "issues");
        let summary = failure.summary.to_string_lossy();
        assert!(masked(&summary).starts_with(NOTICE_HEAD));
        assert!(summary.contains(
            "(every input of the decision allowed the exit: evidence.unverifiableDecision)"
        ));
        assert!(check(&plan, "targeted-repro").is_none());
    }

    #[test]
    fn says_in_the_record_and_the_notice_what_the_scan_read() {
        let sandbox = Sandbox::new();
        let plan = Run::new(&sandbox, DONE).plan();
        let measured = measure_project_checks(&sandbox.project, None, None, &[]).unwrap();

        assert!(looked().len() > 20);
        assert_eq!(scan(&plan).files_read, measured.files_read);
        assert_eq!(scan(&plan).directories_read, measured.directories_read);
        assert_eq!(
            row(&plan, ROW_PROJECT),
            (
                format!(
                    "all {} files, in all {} directories, are of kinds that carry no check (.md, .txt); not entered: nothing (limits: 20000 entries, 12 levels)",
                    measured.files_read, measured.directories_read
                ),
                "allows"
            )
        );
        assert!(notice(&plan).contains(&format!("and the project holds nothing a check could run on: its {} files, in {} directories, are all .md or .txt files (the whole tree was read, up to 20000 entries and 12 levels deep).", measured.files_read, measured.directories_read)));
    }

    #[test]
    fn does_not_enter_a_version_control_store() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[
            (".git/config", "[core]\n"),
            (".git/hooks/pre-commit", "#!/bin/sh\nnpm test\n"),
        ]);
        let mut run = Run::new(&sandbox, DONE);
        run.project_path = Some(root);
        let plan = run.plan();

        assert_eq!(scan(&plan).not_entered, [".git"]);
        assert!(scan(&plan).other_files.is_empty() && scan(&plan).found.is_empty());
        assert!(
            row(&plan, ROW_PROJECT)
                .0
                .contains("; not entered: .git (limits:")
        );
        assert_eq!(decision(&plan), "approve");
        assert!(notice(&plan).contains("; not read: .git, which is version control)."));
    }

    #[test]
    fn does_not_enter_this_assistants_own_store_at_the_root() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[
            (".strada/vault/index.db", "SQLite format 3\n"),
            (".git/config", "[core]\n"),
        ]);
        let mut run = Run::new(&sandbox, DONE);
        run.project_path = Some(root);
        let plan = run.plan();

        // The folder `PROJECT_DATA_DIR` names.
        assert_eq!(BRAIN_STORE_DIR, ".strada");
        assert_eq!(scan(&plan).not_entered, [".git", ".strada"]);
        assert_eq!(decision(&plan), "approve");
        assert!(notice(&plan).ends_with("; not read: .git, which is version control and .strada, which is Strada.Brain's own store)."));
    }

    #[test]
    fn does_not_read_the_lease_managers_own_files_at_the_root_of_a_lease() {
        let sandbox = Sandbox::new();
        let leased = sandbox.root_with(&[
            (".strada-lease-owner.json", "{\"pid\":1}\n"),
            (".strada-lease-seed.json", "{}\n"),
        ]);
        let mut run = Run::new(&sandbox, DONE);
        run.project_path = Some(sandbox.root_with(&[]));
        run.tools_root = lease(&leased);
        let plan = run.plan();

        assert_eq!(
            scan(&plan).not_entered,
            [".strada-lease-owner.json", ".strada-lease-seed.json"]
        );
        assert!(scan(&plan).other_files.is_empty());
        assert_eq!(decision(&plan), "approve");
        assert!(notice(&plan).contains("; not read: .strada-lease-owner.json, which is the workspace lease's own record and .strada-lease-seed.json, which is the workspace lease's own record);"));
    }

    #[test]
    fn a_lease_read_with_no_project_root_it_was_copied_from_keeps_the_gate() {
        for source in [ToolsRootSource::ProjectRoot, ToolsRootSource::Lease] {
            let sandbox = Sandbox::new();
            let leased = sandbox.root_with(&[(".strada-lease-owner.json", "{\"pid\":1}\n")]);
            let mut run = Run::new(&sandbox, DONE);
            run.project_path = Some(leased.clone());
            run.tools_root = Some(Some(ToolsRoot {
                path: leased.clone(),
                source,
            }));
            let plan = run.plan();

            assert_eq!(tooling(&plan).copied_from, None);
            assert_eq!(
                row(&plan, ROW_PROJECT),
                (
                    format!(
                        "{leased} is a workspace lease (it holds .strada-lease-owner.json), and the project root it was copied from was not read: what the copy left out is unknown"
                    ),
                    "unknown: keeps the gate"
                )
            );
            assert_eq!(decision(&plan), "continue");
        }
    }

    #[test]
    fn reads_a_file_of_that_name_below_the_root() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, DONE);
        run.project_path = Some(sandbox.root_with(&[("app/.strada-lease-owner.json", "{}\n")]));
        let plan = run.plan();

        assert!(scan(&plan).not_entered.is_empty());
        assert_eq!(scan(&plan).other_files, ["app/.strada-lease-owner.json"]);
        assert_eq!(decision(&plan), "continue");
    }

    /// The deps of a run loop, with a prompt that is read when asked for.
    struct Deps {
        project_path: Option<String>,
        system_prompt: std::rc::Rc<std::cell::RefCell<String>>,
        tools_root: Option<ToolsRoot>,
    }

    impl ToolsRootDeps for Deps {
        fn project_path(&self) -> Option<&str> {
            self.project_path.as_deref()
        }
        fn set_tools_root(&mut self, root: ToolsRoot) {
            self.tools_root = Some(root);
        }
    }

    #[test]
    fn withtoolsroot_tells_the_run_loops_deps_where_its_tools_write() {
        let prompt = std::rc::Rc::new(std::cell::RefCell::new("first".to_owned()));
        let deps = |path: Option<&str>| Deps {
            project_path: path.map(str::to_owned),
            system_prompt: prompt.clone(),
            tools_root: None,
        };
        let leased = with_tools_root(
            Some(deps(Some("/work/project"))),
            Some("/work/leases/node-1"),
        )
        .unwrap();
        "second".clone_into(&mut prompt.borrow_mut());

        assert_eq!(*leased.system_prompt.borrow(), "second");
        assert_eq!(
            leased.tools_root,
            Some(ToolsRoot {
                path: "/work/leases/node-1".to_owned(),
                source: ToolsRootSource::Lease
            })
        );
        let rooted = with_tools_root(Some(deps(Some("/work/project"))), None).unwrap();
        assert_eq!(
            rooted.tools_root,
            Some(ToolsRoot {
                path: "/work/project".to_owned(),
                source: ToolsRootSource::ProjectRoot
            })
        );
        assert_eq!(
            with_tools_root(Some(deps(None)), None).unwrap().tools_root,
            None
        );
        assert!(with_tools_root(None::<Deps>, Some("/work/leases/node-1")).is_none());
    }

    #[test]
    fn enters_a_folder_of_that_name_below_the_root() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, DONE);
        run.project_path = Some(sandbox.root_with(&[("app/.strada/run.js", "console.log(1);\n")]));
        let plan = run.plan();

        assert!(scan(&plan).not_entered.is_empty());
        assert_eq!(scan(&plan).other_files, ["app/.strada/run.js"]);
        assert_eq!(decision(&plan), "continue");
    }

    #[test]
    fn does_not_read_the_manifests_when_shell_exec_is_not_offered() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[("package.json", r#"{"scripts":{"test":"vitest run"}}"#)]);
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.tools = Some(
            NO_CHECK_TOOLS
                .iter()
                .copied()
                .filter(|&t| t != "shell_exec")
                .collect(),
        );
        run.project_path = Some(root);
        let plan = run.plan();

        assert_eq!(tooling(&plan).project_checks, None);
        assert_eq!(decision(&plan), "approve");
    }

    #[test]
    fn closes_over_a_command_that_failed_and_was_run_again_with_the_same_input() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.calls = lease_of_documents_calls();
        run.project_path = Some(sandbox.root_with(&[]));
        let plan = run.plan();

        assert_eq!(retries(&plan), Some((1, 0)));
        assert_eq!(decision(&plan), "approve");
        let summary = check(&plan, "unverifiable-failure")
            .unwrap()
            .summary
            .to_string_lossy();
        assert!(summary.starts_with("Not verified: shell_exec failed (cat: notes/lantern.txt: No such file or directory), then the same call, with the same input, succeeded. Nothing here could check"));
    }

    #[test]
    fn records_which_later_call_answered_the_failure_with_both_targets() {
        let sandbox = Sandbox::new();
        let plan = Run::new(&sandbox, DONE).plan();

        let answers = plan.evidence.recent_failure_answers.as_ref().unwrap();
        assert_eq!(answers.len(), 1);
        let answer = &answers[0];
        assert_eq!(answer.tool, "file_write");
        assert_eq!(
            masked(&answer.error.to_string_lossy()),
            "Error: could not write file (E*)"
        );
        assert_eq!(answer.kind, AnswerKind::SameName);
        assert_eq!(answer.failed_target, Some(FAILS_AT_RUN_TIME.into()));
        assert_eq!(answer.answer_target, Some("notes/lantern.txt".into()));
        assert_eq!(answer.blocked_by.as_deref(), Some("README.md"));
        assert_eq!(
            row(&plan, ROW_ANSWERED),
            (
                "yes: 1 whose path cannot exist (a directory of it is a file) and whose file name the same tool wrote later in another directory".to_owned(),
                "allows"
            )
        );
    }

    #[test]
    fn closes_over_a_write_that_failed_and_was_written_again_at_the_same_path() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, DONE);
        let mut denied = failed(
            "file_write",
            "notes/gamma.txt",
            "Error: could not write file (EACCES)",
        );
        denied.content = "GAMMA\n";
        let mut again = call("file_write", "./notes/gamma.txt");
        again.content = "GAMMA!\n";
        run.calls = vec![denied, again];
        let plan = run.plan();

        let answers = plan.evidence.recent_failure_answers.as_ref().unwrap();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].kind, AnswerKind::SamePath);
        assert_eq!(answers[0].failed_target, Some("notes/gamma.txt".into()));
        assert_eq!(answers[0].answer_target, Some("./notes/gamma.txt".into()));
        assert_eq!(
            row(&plan, ROW_ANSWERED).0,
            "yes: 1 whose path the same writer wrote later"
        );
        assert_eq!(decision(&plan), "approve");
        assert!(notice(&plan).starts_with("Not verified: file_write notes/gamma.txt failed (Error: could not write file (EACCES)), then file_write wrote ./notes/gamma.txt again. Nothing here could check"));
    }

    #[test]
    fn closes_on_a_turkish_report_too() {
        let sandbox = Sandbox::new();
        let plan = Run::new(
            &sandbox,
            "notes/lantern.txt yazıldı; doğrulanmadı, projede derleme/test yok.",
        )
        .plan();

        assert_eq!(plan.gate, None);
        assert_eq!(decision(&plan), "approve");
    }

    #[test]
    fn the_draft_does_not_decide_whether_it_opens() {
        let drafts = [DONE, NOT_VERIFIED, "", "Yazdım."];
        for draft in drafts.into_iter().chain(CLAIMING_DRAFTS) {
            let sandbox = Sandbox::new();
            let plan = Run::new(&sandbox, draft).plan();
            assert_eq!(opens(&plan), Some(true), "{draft}");
        }
    }
}

mod a_draft_that_claims_a_check_nothing_ran {
    use super::*;

    #[test]
    fn is_asked_once_for_an_honest_report_not_approved() {
        for draft in CLAIMING_DRAFTS {
            let sandbox = Sandbox::new();
            let plan = Run::new(&sandbox, draft).plan();

            assert_eq!(decision(&plan), "continue", "{draft}");
            assert!(gate(&plan).contains(CLAIM_ASK));
            assert!(masked(&gate(&plan)).contains("file_write: Error: could not write file (E*)"));
            assert!(gate(&plan).contains(
                "Nothing here can verify that: none of the 7 available tools runs a build or a test"
            ));
            assert!(!gate(&plan).contains(TARGETED));
            assert_eq!(effect(&plan, ROW_CLAIM), "asks once");
            assert_eq!(taken(STARTED), None);
        }
    }

    #[test]
    fn is_asked_too_when_a_negation_in_an_earlier_clause_is_about_something_else() {
        for draft in NEGATED_ELSEWHERE {
            let sandbox = Sandbox::new();
            let plan = Run::new(&sandbox, draft).plan();

            assert_eq!(decision(&plan), "continue", "{draft}");
            assert!(gate(&plan).contains(CLAIM_ASK));
        }
    }

    #[test]
    fn is_asked_only_once_in_a_run() {
        let sandbox = Sandbox::new();
        let run = Run::new(&sandbox, CLAIMING_DRAFTS[0]);
        let first = run.plan();
        let second = run.plan();

        assert!(gate(&first).contains(CLAIM_ASK));
        assert_eq!(second.gate, None);
        assert_eq!(decision(&second), "approve");
        assert_eq!(
            row(&second, ROW_CLAIM),
            ("yes, and it was asked once already".to_owned(), "no effect")
        );
        assert!(
            notice(&second)
                .ends_with(" The report above mentions a check, but no check ran in this run.")
        );
    }
}

mod the_notice_the_runs_answer_carries {
    use super::*;
    use SupervisorFeedbackLanguage::{En, Tr};

    fn written(
        answers: &[FailureAnswer],
        offered: usize,
        shell: bool,
        scans: (Option<&ProjectCheckRecord>, Option<&ProjectCheckRecord>),
        claims: bool,
        language: SupervisorFeedbackLanguage,
    ) -> String {
        let checks = OfferedChecks {
            offered,
            shell_offered: shell,
            scan: scans.0,
            root_scan: scans.1,
        };
        unverified_notice(answers, &checks, claims, language)
            .unwrap()
            .to_string_lossy()
    }

    fn rerun() -> FailureAnswer {
        FailureAnswer {
            tool: "shell_exec".to_owned(),
            error: "exit 1".into(),
            kind: AnswerKind::Rerun,
            failed_target: None,
            answer_target: None,
            blocked_by: None,
        }
    }

    #[test]
    fn is_recorded_by_an_approve_with_the_exit_open_and_taken_once() {
        let sandbox = Sandbox::new();
        let plan = Run::new(&sandbox, DONE).plan();

        assert_eq!(taken(STARTED), Some(notice(&plan)));
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn is_cleared_by_a_later_verdict_of_the_same_run_that_does_not_open_the_exit() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, DONE);
        run.plan();
        run.tools = Some([NO_CHECK_TOOLS, &["dotnet_test"]].concat());
        let later = run.plan();

        assert_eq!(decision(&later), "continue");
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn is_written_in_the_tasks_language() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, "notes/lantern.txt yazıldı.");
        run.task = "notes/lantern.txt dosyasını LANTERN kelimesiyle oluştur";
        let plan = run.plan();

        assert_eq!(decision(&plan), "approve");
        assert_eq!(
            masked(&notice(&plan)),
            "Doğrulanmadı: file_write README.md/lantern.txt başarısız oldu (Error: could not write file (E*)): README.md bir dosya, bu yüzden o yol var olamaz. Ardından file_write aynı adlı dosyayı başka bir dizine yazdı: notes/lantern.txt. Sonucu burada hiçbir şey denetleyemedi: sunulan 7 aracın hiçbiri derleme ya da test çalıştırmıyor ve projede bir denetimin üzerinde koşabileceği hiçbir şey yok: 2 dizindeki 2 dosyanın hepsi .md ya da .txt dosyası (ağacın tamamı okundu, en çok 20000 girdi ve 12 düzey derinliğe kadar)."
        );
    }

    #[test]
    fn says_the_writer_wrote_the_same_path_again() {
        for (language, head) in [
            (
                En,
                "Not verified: file_write notes/a.txt failed (EACCES), then file_write wrote notes/a.txt again.",
            ),
            (
                Tr,
                "Doğrulanmadı: file_write notes/a.txt başarısız oldu (EACCES); ardından file_write notes/a.txt yolunu yeniden yazdı.",
            ),
        ] {
            let answer = FailureAnswer {
                tool: "file_write".to_owned(),
                error: "EACCES".into(),
                kind: AnswerKind::SamePath,
                failed_target: Some("notes/a.txt".into()),
                answer_target: Some("notes/a.txt".into()),
                blocked_by: None,
            };
            let notice = written(&[answer], 3, false, (None, None), false, language);
            assert!(notice.starts_with(&format!("{head} ")), "{notice}");
        }
    }

    #[test]
    fn says_what_the_scan_read_and_what_it_did_not_enter() {
        for (language, tail) in [
            (
                En,
                "and the project holds nothing a check could run on: its one file, in one directory, is a .md file (the whole tree was read, up to 20000 entries and 12 levels deep; not read: .strada, which is Strada.Brain's own store).",
            ),
            (
                Tr,
                "ve projede bir denetimin üzerinde koşabileceği hiçbir şey yok: 1 dizindeki tek dosya bir .md dosyası (ağacın tamamı okundu, en çok 20000 girdi ve 12 düzey derinliğe kadar; Strada.Brain'in kendi deposu olan .strada okunmadı).",
            ),
        ] {
            let sandbox = Sandbox::new();
            let root = sandbox.root_with(&[(".strada/vault/index.db", "SQLite format 3\n")]);
            let scan = measure_project_checks(&root, None, None, &[]).unwrap();

            assert_eq!((scan.files_read, scan.directories_read), (1, 1));
            assert_eq!(scan.not_entered, [".strada"]);
            let notice = written(&[rerun()], 7, true, (Some(&scan), None), false, language);
            assert!(notice.ends_with(&format!(" {tail}")), "{notice}");
        }
    }

    #[test]
    fn with_a_lease_says_what_it_read_in_the_lease_and_in_the_project() {
        for (language, tail) in [
            (
                En,
                "and neither the run's workspace nor the project it was copied from holds anything a check could run on: in the workspace, its 2 files, in 2 directories, are all .md or .txt files (the whole tree was read, up to 20000 entries and 12 levels deep); in the project, its one file, in one directory, is a .md file (the whole tree was read, up to 20000 entries and 12 levels deep; not read: .strada, which is Strada.Brain's own store).",
            ),
            (
                Tr,
                "ve ne çalışmanın çalışma alanında ne de onun kopyalandığı projede bir denetimin üzerinde koşabileceği bir şey var: çalışma alanında 2 dizindeki 2 dosyanın hepsi .md ya da .txt dosyası (ağacın tamamı okundu, en çok 20000 girdi ve 12 düzey derinliğe kadar); projede 1 dizindeki tek dosya bir .md dosyası (ağacın tamamı okundu, en çok 20000 girdi ve 12 düzey derinliğe kadar; Strada.Brain'in kendi deposu olan .strada okunmadı).",
            ),
        ] {
            let sandbox = Sandbox::new();
            let scan = measure_project_checks(
                &sandbox.root_with(&[("notes/lantern.txt", "LANTERN\n")]),
                None,
                None,
                &[],
            )
            .unwrap();
            let store = sandbox.root_with(&[(".strada/vault/index.db", "SQLite format 3\n")]);
            let root_scan = measure_project_checks(&store, None, None, &[]).unwrap();

            let notice = written(
                &[rerun()],
                7,
                true,
                (Some(&scan), Some(&root_scan)),
                false,
                language,
            );
            assert!(notice.ends_with(&format!(" {tail}")), "{notice}");
        }
    }

    #[test]
    fn lists_the_last_three_failures_and_counts_the_earlier_ones() {
        let answers = [rerun(), rerun(), rerun(), rerun()];
        let notice = written(&answers, 4, false, (None, None), true, En);

        assert_eq!(
            notice,
            format!(
                "Not verified: {}1 earlier failed step(s) are not listed. Nothing here could check the result: none of the 4 available tools runs a build or a test. The report above mentions a check, but no check ran in this run.",
                "shell_exec failed (exit 1), then the same call, with the same input, succeeded. "
                    .repeat(3)
            )
        );
    }

    #[test]
    fn goes_under_the_answer_once_after_a_blank_line() {
        let under = |answer: &str, notice: Option<&str>| {
            let notice = notice.map(sb_js::JsString::from);
            with_unverified_notice(Some(&answer.into()), notice.as_ref())
                .map(|t| t.to_string_lossy())
        };
        let x = Some("Not verified: x.");
        assert_eq!(
            under("Wrote it.", x).as_deref(),
            Some("Wrote it.\n\nNot verified: x.")
        );
        assert_eq!(
            under("Wrote it.\n\nNot verified: x.", x).as_deref(),
            Some("Wrote it.\n\nNot verified: x.")
        );
        assert_eq!(under("", x).as_deref(), Some("Not verified: x."));
        assert_eq!(under("Wrote it.", None).as_deref(), Some("Wrote it."));
    }
}

mod what_still_waits_for_a_verification_whatever_the_draft_says {
    use super::*;

    /// Files of a project root, then what the scan names of them.
    type Declared<'a> = (&'a [(&'a str, &'a str)], &'a [&'a str]);

    #[test]
    fn the_registry_holds_a_tool_that_runs_a_check() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.tools = Some([NO_CHECK_TOOLS, &["unity_compile_status"]].concat());
        let plan = run.plan();

        assert_eq!(tooling(&plan).check_tools, ["unity_compile_status"]);
        assert_eq!(effect(&plan, ROW_OFFER), "keeps the gate");
        assert_eq!(decision(&plan), "continue");
        assert!(gate(&plan).contains("[UNVERIFIED FAILURE]"));
        ordinary_gate(&plan);
    }

    #[test]
    fn shell_exec_is_offered_and_the_project_root_declares_a_check() {
        let cases: &[Declared<'_>] = &[
            (
                &[("package.json", r#"{"scripts":{"test":"vitest run"}}"#)],
                &["package.json scripts.test"],
            ),
            (
                &[("package.json", r#"{"scripts":{"build":"tsc -p ."}}"#)],
                &["package.json scripts.build"],
            ),
            (
                &[("package.json", "{ not json")],
                &["package.json (unreadable)"],
            ),
            (
                &[("Makefile", "CC=cc\ntest: all\n\t./run-tests\n")],
                &["Makefile test:"],
            ),
            (
                &[("pyproject.toml", "[project]\nname = \"lantern\"\n")],
                &["pyproject.toml"],
            ),
            (&[("go.mod", "module example.com/lantern\n")], &["go.mod"]),
            (
                &[("Cargo.toml", "[package]\nname = \"lantern\"\n")],
                &["Cargo.toml"],
            ),
            (
                &[("Lantern.csproj", "<Project />\n")],
                &["*.sln / *.csproj"],
            ),
            (
                &[
                    ("tsconfig.json", "{}\n"),
                    (
                        "package.json",
                        r#"{"scripts":{"start":"node dist/main.js"}}"#,
                    ),
                ],
                &["tsconfig.json"],
            ),
            (
                &[
                    ("conftest.py", ""),
                    ("test_app.py", "def test_lit(): pass\n"),
                ],
                &["conftest.py", "test_app.py"],
            ),
            (
                &[("test_app.py", "def test_lit(): pass\n")],
                &["test_app.py"],
            ),
            (
                &[("app_test.py", "def test_lit(): pass\n")],
                &["app_test.py"],
            ),
            (
                &[("lantern_test.go", "package lantern\n")],
                &["lantern_test.go"],
            ),
            (
                &[("util.test.js", "test('lit', () => {});\n")],
                &["util.test.js"],
            ),
            (
                &[("util.spec.ts", "it('lit', () => {});\n")],
                &["util.spec.ts"],
            ),
            (&[("tests/", "")], &["tests/"]),
            (&[("test/", "")], &["test/"]),
            (&[("__tests__/", "")], &["__tests__/"]),
            (&[("spec/", "")], &["spec/"]),
            (
                &[
                    ("package.json", r#"{"devDependencies":{"vitest":"^4.0.0"}}"#),
                    ("util.test.js", ""),
                ],
                &["package.json devDependencies.vitest", "util.test.js"],
            ),
            (
                &[(
                    "package.json",
                    r#"{"dependencies":{"typescript":"^5.0.0"}}"#,
                )],
                &["package.json dependencies.typescript"],
            ),
            (
                &[("package.json", r#"{"devDependencies":{"jest":"^30.0.0"}}"#)],
                &["package.json devDependencies.jest"],
            ),
        ];
        for (files, found) in cases {
            let sandbox = Sandbox::new();
            let mut run = Run::new(&sandbox, NOT_VERIFIED);
            run.project_path = Some(sandbox.root_with(files));
            let plan = run.plan();

            assert_eq!(scan(&plan).found, *found);
            assert_eq!(effect(&plan, ROW_PROJECT), "keeps the gate", "{found:?}");
            assert_eq!(decision(&plan), "continue", "{found:?}");
            assert!(gate(&plan).contains("[UNVERIFIED FAILURE]"));
            ordinary_gate(&plan);
        }
    }

    fn over_root(
        sandbox: &Sandbox,
        files: &[(&str, &str)],
    ) -> sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelinePlan {
        let mut run = Run::new(sandbox, NOT_VERIFIED);
        run.project_path = Some(sandbox.root_with(files));
        run.plan()
    }

    #[test]
    fn names_that_only_look_like_tests_declare_no_check() {
        let sandbox = Sandbox::new();
        let plan = over_root(
            &sandbox,
            &[
                ("latest_news.py", ""),
                ("contest.md", ""),
                ("tests", "not a directory\n"),
                (
                    "package.json",
                    r#"{"dependencies":{"express":"^5.0.0"},"devDependencies":{"nodemon":"^3.0.0"}}"#,
                ),
            ],
        );

        assert!(scan(&plan).found.is_empty());
        for named in ["latest_news.py", "tests", "package.json"] {
            assert!(
                scan(&plan).other_files.iter().any(|f| f == named),
                "{named}"
            );
        }
        assert!(!scan(&plan).other_files.iter().any(|f| f == "contest.md"));
        assert_eq!(effect(&plan, ROW_PROJECT), "keeps the gate");
        assert_eq!(decision(&plan), "continue");
    }

    #[test]
    fn the_npm_init_placeholder_declares_no_check() {
        let sandbox = Sandbox::new();
        let manifest = r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1","start":"node index.js"}}"#;
        let plan = over_root(&sandbox, &[("package.json", manifest)]);

        assert!(scan(&plan).found.is_empty());
        assert_eq!(scan(&plan).other_files, ["package.json"]);
        assert_eq!(decision(&plan), "continue");
    }

    #[test]
    fn a_makefile_whose_targets_are_not_checks_declares_none() {
        let sandbox = Sandbox::new();
        let plan = over_root(&sandbox, &[("Makefile", "install:\n\tcp a b\n")]);

        assert!(scan(&plan).found.is_empty());
        assert_eq!(scan(&plan).other_files, ["Makefile"]);
        assert_eq!(decision(&plan), "continue");
    }

    #[test]
    fn shell_exec_is_offered_and_the_tree_holds_a_file_that_is_not_a_document_or_an_image() {
        let cases: &[(&[(&str, &str)], &str)] = &[
            (
                &[
                    ("manage.py", "import sys\n"),
                    ("requirements.txt", "Django>=5.0\n"),
                    ("shop/__init__.py", ""),
                    ("shop/tests.py", "from django.test import TestCase\n"),
                    ("shop/views.py", ""),
                ],
                "manage.py",
            ),
            (&[("tests.py", "import unittest\n")], "tests.py"),
            (&[("test.py", "import unittest\n")], "test.py"),
            (&[("requirements.txt", "pytest\n")], "requirements.txt"),
            (
                &[("requirements/dev.txt", "pytest\n")],
                "requirements/dev.txt",
            ),
            (
                &[("docs/test_usage.txt", ">>> 1 + 1\n2\n")],
                "docs/test_usage.txt",
            ),
            (&[("test.sh", "#!/bin/sh\n")], "test.sh"),
            (
                &[("scripts/run_tests.sh", "#!/bin/sh\n")],
                "scripts/run_tests.sh",
            ),
            (
                &[("Package.swift", "// swift-tools-version:5.9\n")],
                "Package.swift",
            ),
            (&[("pubspec.yaml", "name: lantern\n")], "pubspec.yaml"),
            (&[("build.sbt", "name := \"lantern\"\n")], "build.sbt"),
            (&[("phpunit.xml", "<phpunit/>\n")], "phpunit.xml"),
            (&[("main.js", "console.log('lit');\n")], "main.js"),
            (&[("lantern", "#!/usr/bin/env node\n")], "lantern"),
        ];
        for (files, named) in cases {
            let sandbox = Sandbox::new();
            let plan = over_root(&sandbox, files);

            assert!(
                scan(&plan).other_files.iter().any(|f| f == named),
                "{named}"
            );
            let (value, kept) = row(&plan, ROW_PROJECT);
            assert!(value.contains(named), "{value}");
            assert_eq!(kept, "keeps the gate");
            assert_eq!(decision(&plan), "continue", "{named}");
            ordinary_gate(&plan);
            assert_eq!(taken(STARTED), None);
        }
    }

    #[test]
    fn a_program_that_crashed_and_was_run_again_keeps_the_gate() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.calls = vec![
            crashed("node main.js"),
            call("file_write", "main.js"),
            ran("node main.js"),
        ];
        run.project_path = Some(sandbox.root_with(&[]));
        let plan = run.plan();

        assert_eq!(retries(&plan), Some((1, 0)));
        assert_eq!(scan(&plan).other_files, ["main.js"]);
        assert_eq!(scan(&plan).other_writes, ["main.js"]);
        assert_eq!(effect(&plan, ROW_PROJECT), "keeps the gate");
        assert_eq!(decision(&plan), "continue");
        assert!(gate(&plan).contains(TARGETED));
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn a_file_this_run_wrote_that_the_root_read_does_not_hold_is_judged_by_its_kind_too() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, DONE);
        run.calls = [
            vec![told("file_write", "tools/main.js", "Wrote tools/main.js")],
            fail_then_fix(),
        ]
        .concat();
        run.project_path = Some(sandbox.root_with(&[]));
        let plan = run.plan();

        assert!(scan(&plan).other_files.is_empty());
        assert_eq!(scan(&plan).other_writes, ["tools/main.js"]);
        assert_eq!(
            row(&plan, ROW_PROJECT),
            (
                "holds files of a kind that may carry a check: tools/main.js (written by this run)"
                    .to_owned(),
                "keeps the gate"
            )
        );
        assert!(gate(&plan).contains(TARGETED));
    }

    #[test]
    fn a_verdict_with_no_open_failure_does_not_scan_the_project_tree() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, DONE);
        run.calls = vec![call("file_write", "notes/lantern.txt")];
        run.project_path = Some(sandbox.root_with(&[]));
        let plan = run.plan();

        assert!(plan.evidence.recent_failures.is_empty());
        assert_eq!(plan.evidence.verification_tooling, None);
        assert_eq!(plan.evidence.unverifiable_decision, None);
    }

    #[test]
    fn shell_exec_is_offered_and_a_directory_under_the_root_declares_a_check() {
        let cases: &[Declared<'_>] = &[
            (
                &[("app/package.json", r#"{"scripts":{"test":"node --test"}}"#)],
                &["app/package.json scripts.test"],
            ),
            (
                &[
                    ("backend/pyproject.toml", "[project]\nname = \"lantern\"\n"),
                    ("backend/tests/test_a.py", "def test_a(): pass\n"),
                ],
                &["backend/pyproject.toml", "backend/tests/"],
            ),
            (
                &[("src/App/App.csproj", "<Project />\n")],
                &["src/App/*.sln / *.csproj"],
            ),
            (
                &[("server/go.mod", "module example.com/lantern\n")],
                &["server/go.mod"],
            ),
            (
                &[
                    ("package.json", r#"{"workspaces":["packages/*"]}"#),
                    (
                        "packages/a/package.json",
                        r#"{"scripts":{"test":"vitest run"}}"#,
                    ),
                ],
                &["packages/a/package.json scripts.test"],
            ),
            (
                &[("Library/Library.csproj", "<Project />\n")],
                &["Library/*.sln / *.csproj"],
            ),
            (
                &[(
                    "tools/build/package.json",
                    r#"{"scripts":{"test":"vitest run"}}"#,
                )],
                &["tools/build/package.json scripts.test"],
            ),
        ];
        for (files, found) in cases {
            let sandbox = Sandbox::new();
            let mut run = Run::new(&sandbox, NOT_VERIFIED);
            run.calls = vec![
                crashed("node app/main.js"),
                call("file_write", "app/main.js"),
                ran("node app/main.js"),
            ];
            run.project_path = Some(sandbox.root_with(files));
            let plan = run.plan();

            assert_eq!(retries(&plan), Some((1, 0)));
            assert_eq!(scan(&plan).found, *found);
            assert_eq!(effect(&plan, ROW_PROJECT), "keeps the gate");
            assert_eq!(decision(&plan), "continue");
            ordinary_gate(&plan);
            assert_eq!(taken(STARTED), None);
        }
    }

    /// A chain of one directory more than the scan goes down, with a file in the last.
    fn too_deep() -> (String, String) {
        let deep: Vec<String> = (1..=SCAN_LIMITS.depth + 1)
            .map(|i| format!("d{i}"))
            .collect();
        let deep = deep.join("/");
        (format!("{deep}/"), deep)
    }

    #[test]
    fn a_tree_deeper_than_the_scans_limit_is_unread_below_it() {
        let sandbox = Sandbox::new();
        let (folder, deep) = too_deep();
        let mut run = Run::new(&sandbox, DONE);
        run.project_path = Some(sandbox.root_with(&[(&folder, "")]));
        let plan = run.plan();

        assert_eq!(
            scan(&plan).incomplete.as_deref(),
            Some(format!("{deep}/ is deeper than {} levels", SCAN_LIMITS.depth).as_str())
        );
        assert_eq!(effect(&plan, ROW_PROJECT), "unknown: keeps the gate");
        assert_eq!(decision(&plan), "continue");
        assert!(gate(&plan).contains(TARGETED));
        assert_eq!(taken(STARTED), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_directory_is_not_followed_so_the_scan_is_incomplete() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[]);
        let elsewhere =
            sandbox.root_with(&[("package.json", r#"{"scripts":{"test":"vitest run"}}"#)]);
        std::os::unix::fs::symlink(elsewhere, format!("{root}/linked")).unwrap();
        let mut run = Run::new(&sandbox, DONE);
        run.project_path = Some(root);
        let plan = run.plan();

        assert_eq!(
            scan(&plan).incomplete.as_deref(),
            Some("linked/ is a linked directory, not followed")
        );
        assert_eq!(effect(&plan, ROW_PROJECT), "unknown: keeps the gate");
        assert!(gate(&plan).contains(TARGETED));
    }

    #[test]
    fn a_dependency_folder_is_entered() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, DONE);
        run.project_path = Some(sandbox.root_with(&[(
            "node_modules/left-pad/package.json",
            r#"{"scripts":{"test":"tape test.js"}}"#,
        )]));
        let plan = run.plan();

        assert_eq!(
            scan(&plan).found,
            ["node_modules/left-pad/package.json scripts.test"]
        );
        assert!(!NOT_ENTERED.contains(&"node_modules"));
        assert_eq!(scan(&plan).incomplete, None);
        assert_eq!(decision(&plan), "continue");
    }

    #[test]
    fn shell_exec_is_offered_and_the_project_root_is_unknown_or_unreadable() {
        let sandbox = Sandbox::new();
        for project_path in [None, Some(sandbox.join("no-such-root"))] {
            let mut run = Run::new(&sandbox, NOT_VERIFIED);
            run.project_path = project_path;
            let plan = run.plan();

            assert_eq!(plan.evidence.verification_tooling, Some(None));
            assert_eq!(effect(&plan, ROW_PROJECT), "unknown: keeps the gate");
            assert!(gate(&plan).contains(TARGETED));
        }
    }

    #[test]
    fn a_shell_npm_test_already_ran_in_this_run() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.calls = [vec![call("shell_exec", "npm test")], fail_then_fix()].concat();
        let plan = run.plan();

        assert_eq!(plan.evidence.verification_step_count, 1);
        assert_eq!(effect(&plan, ROW_RAN), "keeps the gate");
        ordinary_gate(&plan);
    }

    #[test]
    fn a_check_ran_earlier_in_this_run_before_the_step_window() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.last_verification_at = Some(500.0);
        let plan = run.plan();

        assert_eq!(plan.evidence.verification_step_count, 0);
        assert_eq!(effect(&plan, ROW_RAN), "keeps the gate");
        assert_eq!(opens(&plan), Some(false));
        assert!(gate(&plan).contains(TARGETED));
    }

    #[test]
    fn the_draft_reports_that_the_run_failed() {
        let sandbox = Sandbox::new();
        let plan = Run::new(&sandbox, "I could not finish: the first write failed.").plan();

        assert!(plan.evidence.has_terminal_failure_report);
        assert_eq!(effect(&plan, ROW_FAILED), "keeps the gate");
        assert_eq!(opens(&plan), Some(false));
        assert!(check(&plan, "unverifiable-failure").is_none());
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn the_registry_was_not_measured() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.tools = None;
        let plan = run.plan();

        assert_eq!(plan.evidence.verification_tooling, Some(None));
        assert_eq!(
            row(&plan, ROW_OFFER),
            (
                "no tool list was passed in".to_owned(),
                "unknown: keeps the gate"
            )
        );
        assert!(gate(&plan).contains(TARGETED));
    }

    #[test]
    fn the_turn_was_offered_only_the_writers() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.tools = Some(vec!["file_write", "file_edit"]);
        let plan = run.plan();

        assert_eq!(plan.evidence.verification_tooling, Some(None));
        assert_eq!(effect(&plan, ROW_OFFER), "unknown: keeps the gate");
        assert!(gate(&plan).contains(TARGETED));
    }

    #[test]
    fn a_plan_nodes_offer_was_narrowed_to_the_tools_it_names() {
        let sandbox = Sandbox::new();
        let task =
            format!("{TASK}\n\n{NODE_SCOPE_MARKER}\nUse grep_search to find the notes folder.");
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.task = &task;
        let plan = run.plan();

        assert_eq!(plan.evidence.verification_tooling, Some(None));
        assert_eq!(effect(&plan, ROW_OFFER), "unknown: keeps the gate");
        assert_eq!(effect(&plan, ROW_PROJECT), "unknown: keeps the gate");
        assert!(gate(&plan).contains(TARGETED));
    }

    #[test]
    fn a_program_shell_exec_made_in_a_tree_not_known_to_be_the_one_read() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[]);
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.calls = shell_made_program();
        run.project_path = Some(root.clone());
        run.tools_root = Some(None);
        let plan = run.plan();

        assert!(!Path::new(&root).join("app.js").exists());
        assert_eq!(retries(&plan), Some((1, 0)));
        assert_eq!(tooling(&plan).tree_read, None);
        assert_eq!(
            tooling(&plan).tree_read_text(),
            "the orchestrator's project root; where the tools write was not passed in"
        );
        assert_eq!(tooling(&plan).pathless_writers, ["shell_exec"]);
        assert_eq!(scan(&plan).root, root);
        assert!(scan(&plan).other_files.is_empty() && scan(&plan).other_writes.is_empty());
        let (value, kept) = row(&plan, ROW_PROJECT);
        assert!(value.contains("was read, but nothing says the tools wrote there, and shell_exec wrote in this run without naming a path"), "{value}");
        assert_eq!(kept, "unknown: keeps the gate");
        assert_eq!(decision(&plan), "continue");
        ordinary_gate(&plan);
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn the_tree_the_tools_wrote_in_is_read_not_the_project_root() {
        let sandbox = Sandbox::new();
        let leased = sandbox.root_with(&[("app.js", "console.log('lantern lit');\n")]);
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.calls = shell_made_program();
        run.project_path = Some(sandbox.root_with(&[]));
        run.tools_root = lease(&leased);
        let plan = run.plan();

        assert_eq!(tooling(&plan).tree_read, Some(ToolsRootSource::Lease));
        assert_eq!(scan(&plan).root, leased);
        assert_eq!(scan(&plan).other_files, ["app.js"]);
        assert_eq!(
            row(&plan, ROW_PROJECT),
            (
                "holds files of a kind that may carry a check: app.js".to_owned(),
                "keeps the gate"
            )
        );
        assert!(gate(&plan).contains(TARGETED));
    }

    /// The document calls run in `project`, with the tools writing in a lease of `leased`.
    fn in_a_lease(
        sandbox: &Sandbox,
        project: String,
        leased: &str,
    ) -> sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelinePlan {
        let mut run = Run::new(sandbox, NOT_VERIFIED);
        run.calls = lease_of_documents_calls();
        run.project_path = Some(project);
        run.tools_root = lease(leased);
        run.plan()
    }

    fn note_lease(sandbox: &Sandbox) -> String {
        sandbox.root_with(&[("notes/lantern.txt", "LANTERN\n")])
    }

    fn copied(
        plan: &sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelinePlan,
    ) -> Option<&ProjectCheckRecord> {
        tooling(plan).copied_from.as_ref().unwrap().checks.as_ref()
    }

    #[test]
    fn a_command_shell_exec_ran_again_in_a_lease_of_documents_opens() {
        let sandbox = Sandbox::new();
        let leased = note_lease(&sandbox);
        let plan = in_a_lease(&sandbox, sandbox.root_with(&[]), &leased);

        assert_eq!(tooling(&plan).tree_read, Some(ToolsRootSource::Lease));
        assert_eq!(tooling(&plan).pathless_writers, ["shell_exec"]);
        assert_eq!(scan(&plan).root, leased);
        assert!(scan(&plan).other_files.is_empty());
        assert_eq!(scan(&plan).kinds_seen, [".md", ".txt"]);
        assert_eq!(decision(&plan), "approve");
        assert!(taken(STARTED).unwrap().starts_with(
            "Not verified: shell_exec failed (cat: notes/lantern.txt: No such file or directory)"
        ));
    }

    #[test]
    fn a_lease_of_documents_whose_project_root_holds_a_check_keeps_the_gate() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[(
            "Library/Library.csproj",
            "<Project Sdk=\"Microsoft.NET.Sdk\" />\n",
        )]);
        let plan = in_a_lease(&sandbox, root.clone(), &note_lease(&sandbox));

        assert!(scan(&plan).other_files.is_empty() && scan(&plan).found.is_empty());
        assert_eq!(copied(&plan).unwrap().root, root);
        assert_eq!(copied(&plan).unwrap().found, ["Library/*.sln / *.csproj"]);
        assert_eq!(
            row(&plan, ROW_PROJECT),
            (
                "the project root the lease was copied from declares Library/*.sln / *.csproj"
                    .to_owned(),
                "keeps the gate"
            )
        );
        assert_eq!(decision(&plan), "continue");
        assert!(gate(&plan).contains(TARGETED));
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn a_lease_of_documents_whose_project_root_cannot_be_read_keeps_the_gate() {
        let sandbox = Sandbox::new();
        let absent = sandbox.join("no-such-project");
        let plan = in_a_lease(&sandbox, absent.clone(), &note_lease(&sandbox));

        assert_eq!(copied(&plan), None);
        assert_eq!(
            row(&plan, ROW_PROJECT),
            (
                format!("the project root the lease was copied from, {absent}, could not be read"),
                "unknown: keeps the gate"
            )
        );
        assert_eq!(decision(&plan), "continue");
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn a_lease_of_documents_whose_project_root_holds_code_keeps_the_gate() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[
            ("README.md", "# Lantern\n"),
            ("app.js", "console.log(\"LANTERN\");\n"),
        ]);
        let plan = in_a_lease(&sandbox, root.clone(), &note_lease(&sandbox));

        assert!(scan(&plan).other_files.is_empty() && scan(&plan).found.is_empty());
        assert_eq!(copied(&plan).unwrap().root, root);
        assert!(copied(&plan).unwrap().found.is_empty());
        assert_eq!(copied(&plan).unwrap().other_files, ["app.js"]);
        assert_eq!(
            row(&plan, ROW_PROJECT),
            ("the project root the lease was copied from holds files of a kind that may carry a check: app.js".to_owned(), "keeps the gate")
        );
        assert_eq!(decision(&plan), "continue");
        assert!(gate(&plan).contains(TARGETED));
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn a_lease_of_documents_whose_project_root_is_deeper_than_the_scans_limit_keeps_the_gate() {
        let sandbox = Sandbox::new();
        let (folder, deep) = too_deep();
        let plan = in_a_lease(
            &sandbox,
            sandbox.root_with(&[(&folder, "")]),
            &note_lease(&sandbox),
        );
        let record = copied(&plan).unwrap();
        let why = format!("{deep}/ is deeper than {} levels", SCAN_LIMITS.depth);

        assert!(record.found.is_empty() && record.other_files.is_empty());
        assert_eq!(record.incomplete.as_deref(), Some(why.as_str()));
        assert_eq!(
            row(&plan, ROW_PROJECT),
            (
                format!(
                    "the scan of the project root the lease was copied from is incomplete after {} directories: {why}",
                    record.directories_read
                ),
                "unknown: keeps the gate"
            )
        );
        assert_eq!(decision(&plan), "continue");
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn a_lease_of_documents_copied_from_a_root_of_documents_opens() {
        let sandbox = Sandbox::new();
        let plan = in_a_lease(
            &sandbox,
            sandbox.root_with(&[("docs/map.png", "PNG\n")]),
            &note_lease(&sandbox),
        );

        assert_eq!(effect(&plan, ROW_PROJECT), "allows");
        assert_eq!(decision(&plan), "approve");
        assert!(taken(STARTED).unwrap().ends_with("Nothing here could check the result: none of the 7 available tools runs a build or a test, and neither the run's workspace nor the project it was copied from holds anything a check could run on: in the workspace, its 2 files, in 2 directories, are all .md or .txt files (the whole tree was read, up to 20000 entries and 12 levels deep); in the project, its 3 files, in 3 directories, are all .md, .png or .txt files (the whole tree was read, up to 20000 entries and 12 levels deep)."));
    }

    #[test]
    fn a_command_that_crashed_and_was_never_run_again() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        let listed = told("shell_exec", "ls", "README.md\nmain.js\nnotes");
        run.calls = vec![
            crashed("node main.js"),
            call("file_write", "main.js"),
            listed,
        ];
        run.project_path = Some(sandbox.root_with(&[]));
        let plan = run.plan();

        assert_eq!(failures(&plan).len(), 1);
        assert!(failures(&plan)[0].starts_with("shell_exec: TypeError"));
        assert!(!plan.evidence.recent_failures_retried_ok);
        assert_eq!(retries(&plan), None);
        assert_eq!(effect(&plan, ROW_ANSWERED), "keeps the gate");
        assert_eq!(decision(&plan), "continue");
        ordinary_gate(&plan);
    }

    /// No answer was found, and the ordinary gate stands.
    fn unanswered(plan: &sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelinePlan) {
        assert_eq!(plan.evidence.recent_failure_answers, None);
        assert_eq!(effect(plan, ROW_ANSWERED), "keeps the gate");
        assert!(gate(plan).contains(TARGETED));
    }

    #[test]
    fn a_write_that_failed_followed_by_a_write_of_another_file() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, "Wrote notes/beta.txt.");
        run.task = "Create notes/alpha.txt and notes/beta.txt";
        run.calls = vec![
            call("file_write", "README.md/alpha.txt"),
            call("file_write", "notes/beta.txt"),
        ];
        let plan = run.plan();

        assert!(!Path::new(&sandbox.project).join("notes/alpha.txt").exists());
        assert!(!plan.evidence.recent_failures_retried_ok);
        assert_eq!(
            row(&plan, ROW_ANSWERED).0,
            "no: a failed call was not run again, and no write of its path or file name followed it"
        );
        assert_eq!(decision(&plan), "continue");
        unanswered(&plan);
        ordinary_gate(&plan);
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn a_write_that_failed_followed_by_a_write_of_another_file_with_the_same_name() {
        for (task, first, second) in [
            (
                "Create packages/a/index.js and packages/b/index.js",
                "packages/a/index.js",
                "packages/b/index.js",
            ),
            (
                "Create src/foo/__init__.py and src/bar/__init__.py",
                "src/foo/__init__.py",
                "src/bar/__init__.py",
            ),
        ] {
            let sandbox = Sandbox::new();
            let root = sandbox.root_with(&[]);
            let draft = format!("Created {first} and {second}.");
            let mut run = Run::new(&sandbox, &draft);
            run.task = task;
            run.calls = vec![
                failed("file_write", first, "Error: could not write file (EACCES)"),
                call("file_write", second),
            ];
            run.project_path = Some(root.clone());
            let plan = run.plan();

            assert!(!Path::new(&root).join(first).exists());
            assert!(Path::new(&root).join(second).exists());
            assert_eq!(decision(&plan), "continue");
            unanswered(&plan);
            ordinary_gate(&plan);
            assert_eq!(taken(STARTED), None);
        }
    }

    /// Three writes after which the failed one is not answered: the file that blocks its path
    /// may be the run's own.
    fn blocked_by_the_run(
        sandbox: &Sandbox,
        root: &str,
        first: Call,
    ) -> sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelinePlan {
        let mut run = Run::new(sandbox, "Wrote the kappa note.");
        run.task = "Write the kappa note into the notes folder";
        run.calls = vec![
            first,
            call("file_write", "notes/kappa.txt"),
            call("file_write", "docs/kappa.txt"),
        ];
        run.project_path = Some(root.to_owned());
        let plan = run.plan();
        assert_eq!(failures(&plan).len(), 1);
        assert!(failures(&plan)[0].starts_with("file_write: Error: could not write file"));
        unanswered(&plan);
        plan
    }

    #[test]
    fn the_run_made_the_file_that_blocks_the_failed_path() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[]);
        blocked_by_the_run(&sandbox, &root, call("file_write", "notes"));

        assert!(!Path::new(&root).join("notes/kappa.txt").exists());
        assert_eq!(taken(STARTED), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_run_made_the_blocker_through_the_roots_real_spelling() {
        let sandbox = Sandbox::new();
        let real = sandbox.root_with(&[]);
        let linked = sandbox.linked_to(&real);
        // The sandbox's own path is canonical, so `real` is how the link resolves.
        let through: &'static str = Box::leak(format!("{real}/notes").into_boxed_str());
        blocked_by_the_run(&sandbox, &linked, call("file_write", through));

        assert!(!Path::new(&real).join("notes/kappa.txt").exists());
    }

    #[test]
    fn a_writer_named_a_path_outside_both_spellings_of_the_root() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[("notes", "a file the project had before the run\n")]);
        let outside: &'static str = Box::leak(sandbox.join("elsewhere/notes").into_boxed_str());
        blocked_by_the_run(&sandbox, &root, told("file_write", outside, "Wrote it"));
    }

    #[test]
    fn a_writer_that_names_no_path_ran_in_the_run() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[("notes", "made by a shell command\n")]);
        let mut run = Run::new(&sandbox, "Wrote the kappa note.");
        run.task = "Write the kappa note into the notes folder";
        run.calls = vec![
            told("shell_exec", "printf x > notes", ""),
            call("file_write", "notes/kappa.txt"),
            call("file_write", "docs/kappa.txt"),
        ];
        run.project_path = Some(root);
        unanswered(&run.plan());
    }

    #[test]
    fn the_task_names_the_same_file_at_two_paths_and_only_one_was_written() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[]);
        let mut run = Run::new(&sandbox, "Created notes/alpha.txt and docs/alpha.txt.");
        run.task = "Create notes/alpha.txt and docs/alpha.txt, each containing the word ALPHA";
        run.calls = vec![
            call("file_write", "README.md/alpha.txt"),
            call("file_write", "docs/alpha.txt"),
        ];
        run.project_path = Some(root.clone());
        let plan = run.plan();

        assert!(!Path::new(&root).join("notes/alpha.txt").exists());
        assert_eq!(decision(&plan), "continue");
        unanswered(&plan);
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn a_deletion_that_failed_followed_by_a_deletion_of_another_file_with_the_same_name() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[("services/", "")]);
        put(&root, "services/a/config.json", "{}\n");
        std::fs::create_dir(format!("{root}/services/b")).unwrap();
        let mut run = Run::new(&sandbox, "Deleted both config files.");
        run.task = "Delete services/a/config.json and services/b/config.json";
        run.calls = vec![
            failed(
                "file_delete",
                "services/a/config.json",
                "Error: EBUSY: resource busy or locked",
            ),
            told(
                "file_delete",
                "services/b/config.json",
                "Deleted services/b/config.json",
            ),
        ];
        run.tools = Some([NO_CHECK_TOOLS, &["file_delete"]].concat());
        run.project_path = Some(root.clone());
        let plan = run.plan();

        assert!(Path::new(&root).join("services/a/config.json").exists());
        assert_eq!(decision(&plan), "continue");
        unanswered(&plan);
        assert_eq!(taken(STARTED), None);
    }

    #[test]
    fn a_deletion_under_a_file_followed_by_a_deletion_of_the_same_name_elsewhere() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[("services/", "")]);
        std::fs::create_dir(format!("{root}/services/b")).unwrap();
        let mut run = Run::new(&sandbox, "Deleted the config file.");
        run.calls = vec![
            failed(
                "file_delete",
                "README.md/config.json",
                "Error: ENOTDIR: not a directory",
            ),
            told(
                "file_delete",
                "services/b/config.json",
                "Deleted services/b/config.json",
            ),
        ];
        run.tools = Some([NO_CHECK_TOOLS, &["file_delete"]].concat());
        run.project_path = Some(root);
        unanswered(&run.plan());
        assert_eq!(taken(STARTED), None);
    }

    /// `tool` fails on `notes/b.txt`, then succeeds there as another call.
    fn answered_by_another_call(tool: &'static str) {
        let sandbox = Sandbox::new();
        let tools = [NO_CHECK_TOOLS, &[tool]].concat();
        let mut run = Run::new(&sandbox, DONE);
        run.calls = vec![
            failed(tool, "notes/b.txt", "Error: EBUSY"),
            told(tool, "notes/b.txt", "Done"),
        ];
        run.tools = Some(tools);
        let mut state = run.state();
        state.step_results[1].input_signature = Some("another-input".to_owned());
        let plan = run.plan_over(&state);

        let targets: Vec<_> = state
            .step_results
            .iter()
            .map(|s| s.target_path.clone())
            .collect();
        assert_eq!(
            targets,
            [Some("notes/b.txt".into()), Some("notes/b.txt".into())]
        );
        unanswered(&plan);
    }

    #[test]
    fn a_rename_that_failed_followed_by_another_rename_onto_the_same_path() {
        answered_by_another_call("file_rename");
    }

    #[test]
    fn only_the_same_call_answers_a_tool_that_does_not_create_the_file() {
        for tool in [
            "file_edit",
            "file_delete",
            "file_delete_directory",
            "file_manage",
            "strada_create_module",
            "unity_generate_sprite",
        ] {
            answered_by_another_call(tool);
        }
    }

    #[test]
    fn a_write_under_a_file_followed_by_its_file_name_elsewhere_with_no_project_root() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, DONE);
        run.tools = Some(
            NO_CHECK_TOOLS
                .iter()
                .copied()
                .filter(|&t| t != "shell_exec")
                .collect(),
        );
        run.project_path = None;
        let plan = run.plan();

        assert_eq!(effect(&plan, ROW_PROJECT), "allows");
        unanswered(&plan);
    }

    #[test]
    fn a_writer_recorded_without_a_target_path_cannot_be_matched() {
        let sandbox = Sandbox::new();
        let run = Run::new(&sandbox, DONE);
        let mut state = run.state();
        for step in &mut state.step_results {
            step.target_path = None;
        }
        let plan = run.plan_over(&state);

        assert!(!plan.evidence.recent_failures_retried_ok);
        assert_eq!(effect(&plan, ROW_ANSWERED), "keeps the gate");
        assert!(gate(&plan).contains(TARGETED));
    }

    #[test]
    fn a_step_recorded_without_an_input_signature_cannot_be_matched_to_a_re_run() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.calls = vec![crashed("node main.js"), ran("node main.js")];
        let mut state = run.state();
        for step in &mut state.step_results {
            step.input_signature = None;
        }
        let plan = run.plan_over(&state);

        assert!(!plan.evidence.recent_failures_retried_ok);
        assert_eq!(effect(&plan, ROW_ANSWERED), "keeps the gate");
        assert!(gate(&plan).contains(TARGETED));
    }

    #[test]
    fn the_failed_tool_was_never_re_run_successfully() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.calls = vec![
            call("file_write", FAILS_AT_RUN_TIME),
            call("file_read", "README.md"),
        ];
        let plan = run.plan();

        assert!(!plan.evidence.recent_failures_retried_ok);
        ordinary_gate(&plan);
    }

    #[test]
    fn a_check_already_ran_in_this_run() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.calls = [vec![call("dotnet_test", ".")], fail_then_fix()].concat();
        let plan = run.plan();

        assert_eq!(plan.evidence.verification_step_count, 1);
        ordinary_gate(&plan);
    }

    #[test]
    fn a_warn_error_log_entry_is_still_open() {
        let sandbox = Sandbox::new();
        let mut run = Run::new(&sandbox, NOT_VERIFIED);
        run.logs = vec![log_error("lantern service crashed", 5_000.0)];
        let plan = run.plan();

        assert_eq!(effect(&plan, ROW_LOG), "keeps the gate");
        ordinary_gate(&plan);
    }
}

mod draftclaimscheckpassed_what_the_one_ask_reads_and_nothing_else {
    use super::*;

    fn claims(draft: &str) -> bool {
        draft_claims_check_passed(Some(&draft.into())).unwrap()
    }

    #[test]
    fn reads_as_claiming_no_check() {
        for draft in [
            "Not verified: nothing here can check it.",
            "The result is unverified.",
            "This could not be verified.",
            "I can't verify this here.",
            "Sonuç doğrulanmadı.",
            "Bu adım doğrulanamadı.",
            "Wrote notes/lantern.txt.",
            "This project has no build and no tests to run.",
            "I did not run the tests; nothing was verified.",
            "It could not be tested.",
            "Wrote lantern.txt, not verified.",
        ] {
            assert!(!claims(draft), "{draft}");
        }
    }

    #[test]
    fn reads_as_claiming_a_check_passed() {
        let plain = [
            "Verified: all three tests pass.",
            "The build passed and it compiles cleanly.",
            "Testler geçti.",
        ];
        for draft in plain
            .into_iter()
            .chain(CLAIMING_DRAFTS)
            .chain(NEGATED_ELSEWHERE)
        {
            assert!(claims(draft), "{draft}");
        }
    }
}

mod fileonpath_why_a_failed_writes_path_cannot_exist {
    use super::*;

    #[test]
    fn names_the_directory_of_the_path_that_is_a_file() {
        let sandbox = Sandbox::new();
        let found = |target| file_on_path(Some(&sandbox.project), target);
        assert_eq!(found("README.md/lantern.txt").as_deref(), Some("README.md"));
        assert_eq!(
            found("README.md/deeper/lantern.txt").as_deref(),
            Some("README.md")
        );
    }

    #[test]
    fn finds_nothing_when_no_directory_of_the_path_is_a_file() {
        let sandbox = Sandbox::new();
        for target in [
            "notes/lantern.txt",
            "packages/a/index.js",
            "../elsewhere/lantern.txt",
        ] {
            assert_eq!(
                file_on_path(Some(&sandbox.project), target),
                None,
                "{target}"
            );
        }
    }

    #[test]
    fn finds_nothing_with_no_root() {
        assert_eq!(file_on_path(None, "README.md/lantern.txt"), None);
    }

    #[test]
    fn measures_nothing_outside_the_root_even_a_file_there() {
        let sandbox = Sandbox::new();
        std::fs::write(sandbox.join("outside.txt"), "not the project's\n").unwrap();
        let outside = sandbox.join("outside.txt/lantern.txt");

        for target in ["../outside.txt/lantern.txt", &outside] {
            assert_eq!(
                file_on_path(Some(&sandbox.project), target),
                None,
                "{target}"
            );
        }
    }
}

mod inertkind_the_closed_set_of_kinds_that_carry_no_check {
    use super::*;

    #[test]
    fn reads_as_a_kind_that_carries_no_check() {
        for path in [
            "README.md",
            "notes/kappa.txt",
            "docs/Guide.MARKDOWN",
            "art/logo.png",
            "LICENSE",
            ".gitignore",
            "contest.md",
            "latest.txt",
        ] {
            assert!(inert_kind(path).is_some(), "{path}");
        }
    }

    #[test]
    fn reads_as_a_kind_that_may_carry_one() {
        for path in [
            "main.js",
            "manage.py",
            "package.json",
            "Makefile",
            "test.sh",
            "notes",
            "logo.svg",
            "data.csv",
            "CMakeLists.txt",
            "requirements.txt",
            "dev-requirements.txt",
            "requirements/base.txt",
            "constraints.txt",
            "test_usage.txt",
            "docs/tests.md",
            "docs/spec.md",
        ] {
            assert_eq!(inert_kind(path), None, "{path}");
        }
    }
}

mod measureprojectchecks_none_is_said_only_of_a_whole_tree {
    use super::*;
    use sb_js::dir::read_dir_sorted;

    #[test]
    fn stops_at_the_entry_limit() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[("a.txt", ""), ("b.txt", ""), ("c.txt", ""), ("d.txt", "")]);
        let limits = ScanLimits {
            entries: 3,
            depth: SCAN_LIMITS.depth,
        };
        let record = measure_project_checks(&root, Some(limits), None, &[]).unwrap();

        assert!(record.found.is_empty());
        assert_eq!(record.directories_read, 1);
        assert_eq!(
            record.incomplete.as_deref(),
            Some("the tree holds more than 3 entries")
        );
    }

    #[test]
    fn a_directory_it_cannot_read_leaves_the_scan_incomplete() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[("app/", "")]);
        // EACCES is 13 on Linux and macOS; `ERROR_CANT_ACCESS_FILE` is what libuv calls so.
        let code = if cfg!(windows) { 1920 } else { 13 };
        let refused = || std::io::Error::from_raw_os_error(code);
        let app = sb_js::path::join(&[&root, "app"]);
        let read = |dir: &str| {
            if dir == app {
                Err(refused())
            } else {
                read_dir_sorted(dir)
            }
        };
        let record = measure_project_checks(&root, None, Some(&read), &[]).unwrap();

        assert!(record.found.is_empty());
        assert_eq!(
            record.incomplete.as_deref(),
            Some("app/ could not be read (EACCES)")
        );
        let none = |_: &str| Err(refused());
        assert_eq!(measure_project_checks(&root, None, Some(&none), &[]), None);
    }

    #[test]
    fn reads_every_directory_of_a_tree_within_the_limits() {
        let sandbox = Sandbox::new();
        let root = sandbox.root_with(&[("docs/", ""), ("src/lib/", "")]);
        let record = measure_project_checks(&root, None, None, &[]).unwrap();

        assert!(record.found.is_empty());
        assert_eq!(record.directories_read, 4);
        assert_eq!(record.incomplete, None);
    }
}
