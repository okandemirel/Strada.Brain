//! `supervisor/__tests__/result-aggregator.test.ts`. The `verify` wrapper has no counterpart:
//! its cases read the results of `verify_with_report`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::config::subsystem_config_types::{VerificationConfig, VerificationMode};
use sb_contracts::supervisor::supervisor_types::{
    FileChange, FileChangeAction, NodeResult, NodeStatus, VerificationReport,
};
use sb_goals::supervisor::supervisor_types::{Unanswered, Verdict, VerificationVerdict};
use sb_orchestrate::supervisor::result_aggregator::{ResultAggregator, VerifyFn};

use NodeStatus::{Cancelled, Failed, Ok as Done, Skipped};

fn result(id: &str, status: NodeStatus, output: &str) -> NodeResult {
    NodeResult {
        node_id: id.to_owned(),
        status,
        output: output.into(),
        blocked_reason: None,
        artifacts: Vec::new(),
        tool_results: Vec::new(),
        provider: "claude".to_owned(),
        model: "worker-model".to_owned(),
        cost: 0.001,
        duration: 1000.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}

fn blocked(id: &str, reason: &str) -> NodeResult {
    NodeResult {
        blocked_reason: Some(reason.into()),
        ..result(id, Failed, reason)
    }
}

fn with_files(id: &str, files: &[(&str, FileChangeAction)]) -> NodeResult {
    NodeResult {
        artifacts: files
            .iter()
            .map(|(path, action)| FileChange {
                path: (*path).to_owned(),
                action: *action,
            })
            .collect(),
        ..result(id, Done, "done")
    }
}

fn config(mode: VerificationMode, max_verification_cost: f64) -> VerificationConfig {
    VerificationConfig {
        mode,
        sampling_rate: 0.0,
        prefer_different_provider: true,
        max_verification_cost,
    }
}

fn disabled() -> ResultAggregator {
    ResultAggregator::new(config(VerificationMode::Disabled, 15.0), None, None)
}

/// The nodes the verifier was asked about.
type Asked = Rc<RefCell<Vec<String>>>;

/// `vi.fn()` answering `replies` in order, the last one repeating.
fn verifier(replies: Vec<VerificationVerdict>) -> (VerifyFn, Asked) {
    let asked: Asked = Rc::default();
    let kept = asked.clone();
    let at = Rc::new(Cell::new(0));
    let f: VerifyFn = Rc::new(move |node: NodeResult| {
        kept.borrow_mut().push(node.node_id);
        let reply = replies.get(at.get()).or_else(|| replies.last()).cloned();
        at.set(at.get() + 1);
        sb_rt::start(async move { Ok(reply.expect("a scripted verdict")) })
    });
    (f, asked)
}

fn verdict(verdict: Verdict, provider: &str, issues: &[&str]) -> VerificationVerdict {
    VerificationVerdict {
        verdict,
        issues: (!issues.is_empty()).then(|| issues.iter().map(|&i| i.into()).collect()),
        verifier_provider: provider.to_owned(),
        independent: None,
        unanswered: None,
    }
}

fn approve() -> VerificationVerdict {
    verdict(Verdict::Approve, "deepseek", &[])
}

fn verifying(f: VerifyFn, mode: VerificationMode, max: f64) -> ResultAggregator {
    ResultAggregator::new(config(mode, max), Some(f), None)
}

fn always(f: VerifyFn) -> ResultAggregator {
    verifying(f, VerificationMode::Always, 15.0)
}

/// `agg.verify(results)`.
async fn verify(agg: &ResultAggregator, results: Vec<NodeResult>) -> Vec<NodeResult> {
    agg.verify_with_report(results).await.unwrap().0
}

fn report(counts: [f64; 6]) -> VerificationReport {
    let [
        candidates,
        verified,
        approved,
        flagged,
        rejected,
        not_verified,
    ] = counts;
    VerificationReport {
        candidates,
        verified,
        approved,
        flagged,
        rejected,
        not_verified,
        same_provider: None,
    }
}

fn run(body: impl Future<Output = ()> + 'static) {
    sb_rt::run(body).unwrap();
}

fn text(result: &NodeResult) -> String {
    result.output.to_string_lossy()
}

#[test]
fn separates_results_by_status() {
    let collected = disabled().collect(&[
        result("A", Done, "Schema created"),
        result("B", Failed, "Error"),
        blocked("C", "Need user input"),
        result("D", Done, "Endpoint ready"),
        result("E", Skipped, "done"),
    ]);
    assert_eq!(collected.succeeded.len(), 2);
    assert_eq!(collected.failed.len(), 1);
    assert_eq!(collected.blocked.len(), 1);
    assert_eq!(collected.skipped.len(), 1);
}

#[test]
fn produces_full_success_output() {
    let out = disabled().synthesize(
        vec![
            result("A", Done, "DB schema created with users table"),
            result("B", Done, "JWT middleware implemented"),
        ],
        None,
    );
    assert!(out.success);
    assert!(!out.partial);
    let said = out.output.to_string_lossy();
    assert!(said.contains("DB schema"));
    assert!(said.contains("JWT middleware"));
    assert_eq!(out.succeeded, 2.0);
    assert!((out.total_cost - 0.002).abs() < 0.005);
}

#[test]
fn does_not_let_a_cancelled_sibling_downgrade_an_otherwise_successful_task_audit_13() {
    let out = disabled().synthesize(
        vec![
            result("A", Done, "Implemented the feature"),
            result("B", Cancelled, "was cut short"),
        ],
        None,
    );
    assert!(out.success);
    assert!(out.partial);
    assert_eq!(out.failed, 0.0);
    assert!(
        out.output
            .to_string_lossy()
            .contains("Implemented the feature")
    );
}

#[test]
fn excludes_cancelled_nodes_from_the_failure_count_in_a_mixed_result() {
    let out = disabled().synthesize(
        vec![
            result("A", Done, "done"),
            result("B", Failed, "real error"),
            result("C", Cancelled, "cut short"),
        ],
        None,
    );
    assert_eq!(out.failed, 1.0);
    assert_eq!(out.succeeded, 1.0);
}

#[test]
fn produces_partial_success_output() {
    let out = disabled().synthesize(
        vec![
            result("A", Done, "Schema created"),
            result("B", Failed, "Rate limit exceeded"),
            result("C", Skipped, "done"),
        ],
        None,
    );
    assert!(!out.success);
    assert!(out.partial);
    assert_eq!(out.succeeded, 1.0);
    assert_eq!(out.failed, 1.0);
    assert_eq!(out.skipped, 1.0);
}

#[test]
fn produces_total_failure_output() {
    let out = disabled().synthesize(
        vec![
            result("A", Failed, "Error 1"),
            result("B", Failed, "Error 2"),
        ],
        None,
    );
    assert!(!out.success);
    assert!(!out.partial);
}

#[test]
fn does_not_say_all_nodes_failed_when_zero_nodes_failed_all_skipped() {
    let out = disabled().synthesize(
        ["A", "B", "C"]
            .map(|id| result(id, Skipped, "Skipped: budget exhausted"))
            .to_vec(),
        None,
    );
    assert!(!out.success);
    assert!(!out.partial);
    assert_eq!(out.failed, 0.0);
    assert_eq!(out.skipped, 3.0);
    let said = out.output.to_string_lossy();
    assert!(!said.contains("All nodes failed"));
    assert_eq!(
        said,
        "Steps finished: 0 of 3.\n\n\
         Did not start step 1 (too many steps had failed, so no new step was started)\n\
         Did not start step 2 (too many steps had failed, so no new step was started)\n\
         Did not start step 3 (too many steps had failed, so no new step was started)"
    );
}

#[test]
fn does_not_say_all_nodes_failed_when_some_nodes_were_skipped_or_cancelled_and_names_the_skip_reason()
 {
    let out = disabled().synthesize(
        vec![
            result("A", Failed, "boom A"),
            result("B", Failed, "boom B"),
            result("C", Skipped, "Skipped: dependency failed"),
            result("D", Cancelled, "cut short"),
        ],
        None,
    );
    assert!(!out.success);
    assert_eq!(out.failed, 2.0);
    assert_eq!(out.skipped, 1.0);
    let said = out.output.to_string_lossy();
    assert!(!said.contains("All nodes failed"));
    assert_eq!(
        said,
        "Steps finished: 0 of 4.\n\n\
         Could not finish step 1 (boom A)\n\
         Could not finish step 2 (boom B)\n\
         Did not start step 3 (a step it depends on did not finish)\n\
         Stopped step 4 before it finished"
    );
}

#[test]
fn keeps_the_skip_reason_in_a_partial_result() {
    let out = disabled().synthesize(
        vec![
            result("A", Done, "did A"),
            result("B", Skipped, "Skipped: budget exhausted"),
            result("C", Skipped, "Skipped: dependency failed"),
        ],
        None,
    );
    assert!(out.partial);
    assert_eq!(
        out.output.to_string_lossy(),
        "Steps finished: 1 of 3.\n\n\
         Finished step 1:\ndid A\n\n\
         Did not start step 2 (too many steps had failed, so no new step was started)\n\
         Did not start step 3 (a step it depends on did not finish)"
    );
}

#[test]
fn treats_blocked_node_results_as_partial_work_instead_of_total_failure() {
    let out = disabled().synthesize(
        vec![
            blocked("A", "Need clarification from the user"),
            blocked("B", "Missing API credentials"),
        ],
        None,
    );
    assert!(!out.success);
    assert!(out.partial);
    assert_eq!(out.failed, 2.0);
    assert_eq!(
        out.output.to_string_lossy(),
        "Steps finished: 0 of 2.\n\n\
         Could not finish step 1 (Need clarification from the user)\n\
         Could not finish step 2 (Missing API credentials)"
    );
}

#[test]
fn detects_file_conflicts_between_nodes() {
    use FileChangeAction::{Create, Modify};
    let conflicts = disabled().detect_conflicts(&[
        with_files("A", &[("src/auth.ts", Modify)]),
        with_files("B", &[("src/auth.ts", Modify), ("src/db.ts", Create)]),
        with_files("C", &[("src/db.ts", Modify)]),
    ]);
    assert!(conflicts.contains(&"src/auth.ts".to_owned()));
    assert!(conflicts.contains(&"src/db.ts".to_owned()));
}

#[test]
fn returns_empty_when_no_conflicts() {
    use FileChangeAction::Create;
    let conflicts = disabled().detect_conflicts(&[
        with_files("A", &[("src/auth.ts", Create)]),
        with_files("B", &[("src/db.ts", Create)]),
    ]);
    assert!(conflicts.is_empty());
}

#[test]
fn skips_verification_in_disabled_mode() {
    run(async {
        let (f, asked) = verifier(vec![]);
        let agg = verifying(f, VerificationMode::Disabled, 15.0);
        let results = vec![result("A", Done, "done")];
        assert_eq!(verify(&agg, results.clone()).await, results);
        assert!(asked.borrow().is_empty());
    });
}

#[test]
fn reports_zero_verified_nodes_in_disabled_mode_instead_of_an_implicit_pass() {
    run(async {
        let (f, _) = verifier(vec![]);
        let agg = verifying(f, VerificationMode::Disabled, 15.0);
        let (results, got) = agg
            .verify_with_report(vec![result("A", Done, "done"), result("B", Failed, "done")])
            .await
            .unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(got, report([1.0, 0.0, 0.0, 0.0, 0.0, 1.0]));
    });
}

#[test]
fn counts_a_skipped_verdict_as_not_verified_and_flags_rejects_as_verified() {
    run(async {
        let (f, _) = verifier(vec![
            verdict(Verdict::Skipped, "claude", &["not critical"]),
            verdict(Verdict::FlagIssues, "deepseek", &["no verifier"]),
            verdict(Verdict::Reject, "deepseek", &["broken"]),
        ]);
        let (results, got) = always(f)
            .verify_with_report(["A", "B", "C"].map(|id| result(id, Done, "done")).to_vec())
            .await
            .unwrap();
        assert_eq!(got, report([3.0, 2.0, 0.0, 1.0, 1.0, 1.0]));
        assert_eq!(results[0].node_id, "A");
        assert_eq!(results[0].status, Done);
        assert_eq!(text(&results[0]), "done");
        assert_eq!(results[2].node_id, "C");
        assert_eq!(results[2].status, Failed);
    });
}

#[test]
fn verifies_all_nodes_in_always_mode() {
    run(async {
        let (f, asked) = verifier(vec![approve()]);
        verify(
            &always(f),
            vec![result("A", Done, "done"), result("B", Done, "done")],
        )
        .await;
        assert_eq!(asked.borrow().len(), 2);
    });
}

#[test]
fn only_verifies_ok_results_skips_failed_skipped() {
    run(async {
        let (f, asked) = verifier(vec![approve()]);
        verify(
            &always(f),
            vec![
                result("A", Done, "done"),
                result("B", Failed, "done"),
                result("C", Skipped, "done"),
            ],
        )
        .await;
        assert_eq!(asked.borrow().len(), 1);
    });
}

#[test]
fn marks_explicitly_rejected_nodes_as_failed_while_keeping_result_order_stable() {
    run(async {
        let (f, _) = verifier(vec![
            verdict(Verdict::Reject, "deepseek", &["Missing verification"]),
            approve(),
        ]);
        let verified = verify(
            &always(f),
            vec![result("A", Done, "done"), result("B", Done, "done")],
        )
        .await;
        assert_eq!(verified[0].node_id, "A");
        assert_eq!(verified[0].status, Failed);
        assert_eq!(
            text(&verified[0]),
            "Verification rejected: Missing verification"
        );
        assert_eq!(verified[1].node_id, "B");
        assert_eq!(verified[1].status, Done);
    });
}

#[test]
fn a_rejection_that_names_work_fails_the_node_however_it_opens_codex_2026_09_11_m6() {
    run(async {
        let (f, _) = verifier(vec![verdict(
            Verdict::Reject,
            "deepseek",
            &["Output is incomplete: player movement was never implemented."],
        )]);
        let agg = always(f);
        let node = with_files("A", &[("Assets/Player.cs", FileChangeAction::Modify)]);
        let verified = verify(&agg, vec![node]).await;
        assert_eq!(verified[0].status, Failed);
        assert!(text(&verified[0]).contains("Verification rejected"));
        assert!(!agg.synthesize(verified, None).success);
    });
}

#[test]
fn a_check_that_did_not_answer_is_named_in_the_nodes_output_codex_2026_09_12_p8() {
    run(async {
        let (f, _) = verifier(vec![verdict(
            Verdict::Skipped,
            "timeout",
            &["verification did not answer within 300s"],
        )]);
        let verified = verify(&always(f), vec![result("A", Done, "done")]).await;
        assert!(text(&verified[0]).contains("NOT VERIFIED"));
        assert!(text(&verified[0]).contains("did not answer"));
        assert_eq!(verified[0].status, Done);

        let (f, _) = verifier(vec![verdict(
            Verdict::Skipped,
            "deepseek",
            &["not a critical node"],
        )]);
        let agg = verifying(f, VerificationMode::CriticalOnly, 15.0);
        let skipped = verify(&agg, vec![result("B", Done, "done")]).await;
        assert!(!text(&skipped[0]).contains("NOT VERIFIED"));
    });
}

#[test]
fn a_review_nobody_performed_is_counted_not_verified_and_named_in_the_output() {
    run(async {
        let (f, _) = verifier(vec![
            VerificationVerdict {
                unanswered: Some(Unanswered::NoHealthyVerifier),
                ..verdict(
                    Verdict::Skipped,
                    "claude",
                    &["verification_skipped: no HEALTHY cross-provider verifier"],
                )
            },
            VerificationVerdict {
                unanswered: Some(Unanswered::Threw),
                independent: Some(false),
                ..verdict(
                    Verdict::Skipped,
                    "claude (same provider — no independent verifier was healthy)",
                    &["socket hang up"],
                )
            },
        ]);
        let (verified, got) = always(f)
            .verify_with_report(vec![result("A", Done, "done"), result("B", Done, "done")])
            .await
            .unwrap();
        assert_eq!(got, report([2.0, 0.0, 0.0, 0.0, 0.0, 2.0]));
        assert!(
            text(&verified[0]).contains(
                "[NOT VERIFIED — verification_skipped: no HEALTHY cross-provider verifier]"
            )
        );
        assert!(text(&verified[1]).contains("[NOT VERIFIED — socket hang up]"));
        assert!(!text(&verified[0]).contains("VERIFIER FLAGS"));
        assert!(verified.iter().all(|r| r.status == Done));
    });
}

#[test]
fn a_rejection_in_any_script_fails_the_node_codex_2026_09_11_o21() {
    run(async {
        let (f, _) = verifier(vec![verdict(
            Verdict::Reject,
            "deepseek",
            &["Output is incomplete: 玩家移动从未实现。"],
        )]);
        let agg = always(f);
        let node = with_files("A", &[("Assets/Player.cs", FileChangeAction::Modify)]);
        let verified = verify(&agg, vec![node]).await;
        assert_eq!(verified[0].status, Failed);
        assert!(!agg.synthesize(verified, None).success);
    });
}

#[test]
fn a_rejected_report_does_not_fail_a_node_whose_files_landed_measured_2026_09_09_committed_files_no_node_succeeded()
 {
    run(async {
        let (f, _) = verifier(vec![verdict(
            Verdict::Reject,
            "deepseek",
            &["Task output incomplete: only meta-statement"],
        )]);
        let landed = with_files(
            "A",
            &[("Assets/Prefabs/Slime.prefab", FileChangeAction::Modify)],
        );
        let verified = verify(&always(f), vec![landed, result("B", Done, "done")]).await;
        assert_eq!(verified[0].status, Done);
        assert!(text(&verified[0]).contains("VERIFIER REJECTED THE REPORT"));
        assert!(text(&verified[0]).contains("1 file(s)"));
        assert_eq!(verified[1].status, Failed);
    });
}

fn costing(id: &str, cost: f64) -> NodeResult {
    NodeResult {
        cost,
        ..result(id, Done, "done")
    }
}

#[test]
fn stops_verifying_once_the_configured_verification_budget_would_be_exceeded() {
    run(async {
        let (f, asked) = verifier(vec![approve()]);
        let agg = verifying(f, VerificationMode::Always, 0.15);
        verify(&agg, vec![costing("A", 1.0), costing("B", 1.0)]).await;
        assert_eq!(*asked.borrow(), ["A"]);
    });
}

#[test]
fn continues_verifying_cheaper_nodes_after_one_node_exceeds_the_budget_m16() {
    run(async {
        let (f, asked) = verifier(vec![approve()]);
        let agg = verifying(f, VerificationMode::Always, 0.15);
        verify(&agg, vec![costing("A", 10.0), costing("B", 0.5)]).await;
        assert_eq!(*asked.borrow(), ["B"]);
    });
}
