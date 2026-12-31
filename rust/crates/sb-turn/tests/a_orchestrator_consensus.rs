//! `src/agents/orchestrator-consensus.test.ts`.

#![allow(clippy::unwrap_used)]

mod a_common;

use std::rc::Rc;

use a_common::*;
use sb_contracts::LocalFuture;
use sb_contracts::agent_core::routing::routing_types::{
    ConsensusResult, ConsensusStrategy, ConsensusUsageEntry, ExecutionRole, OriginalOutput,
    TaskClassification, TaskCriticality, TaskType,
};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_kernel::agent_core::routing::consensus_manager::VerifyParams;
use sb_turn::agents::orchestrator_consensus::*;
use sb_turn::agents::orchestrator_supervisor_routing::SupervisorAssignment;

struct Manager(ConsensusResult);

impl Consulting for Manager {
    fn should_consult(&self, _: f64, _: TaskClassification, _: f64) -> ConsensusStrategy {
        ConsensusStrategy::Review
    }

    fn verify(self: Rc<Self>, _: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        let result = self.0.clone();
        Box::pin(async move { result })
    }
}

fn result(agreed: bool, reasoning: Option<&str>) -> ConsensusResult {
    ConsensusResult {
        agreed,
        strategy: ConsensusStrategy::Review,
        original_provider: "openai".to_owned(),
        review_provider: Some("opencode".to_owned()),
        reasoning: reasoning.map(js),
        usages: None,
        unanswered: None,
    }
}

fn disagreement() -> ConsensusResult {
    result(false, Some("The delete targets the wrong directory"))
}

fn assignment(model_id: Option<&str>) -> SupervisorAssignment {
    SupervisorAssignment {
        role: ExecutionRole::Reviewer,
        provider_name: "opencode".to_owned(),
        model_id: model_id.map(str::to_owned),
        provider: provider("opencode"),
        reason: "diversity".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }
}

fn base_params(answer: ConsensusResult) -> ConsensusVerificationParams {
    ConsensusVerificationParams {
        consensus_manager: Rc::new(Manager(answer)),
        available_provider_count: 2.0,
        task_class: task(TaskType::DestructiveOperation, TaskCriticality::Critical),
        confidence: 0.3,
        original_output: OriginalOutput {
            text: Some(js("rm -rf build/")),
            tool_calls: None,
        },
        original_provider_name: "openai".to_owned(),
        prompt: js("clean the build outputs"),
        review_assignment: Some(assignment(None)),
        chat_id: Some("chat-1".to_owned()),
        identity_key: "id-1".to_owned(),
        log_label: None,
        on_usage: None,
        record_execution_trace: Rc::new(|_| {}),
        record_phase_outcome: Rc::new(|_| {}),
    }
}

fn with_usage(mut params: ConsensusVerificationParams) -> Calls<TaskUsageEvent> {
    let seen: Calls<TaskUsageEvent> = Calls::default();
    let sink = Rc::clone(&seen);
    params.on_usage = Some(Rc::new(move |event| {
        sink.borrow_mut().push(event);
        Ok(())
    }));
    let calls = Rc::clone(&seen);
    run(async move {
        run_consensus_verification(params).await.unwrap();
    });
    calls
}

#[test]
fn books_the_reviewers_own_spend_through_onusage_attributed_to_the_review_provider_audit_03_3_d22()
{
    let entry = |provider: Option<&str>, model: Option<&str>, input_tokens, output_tokens| {
        ConsensusUsageEntry {
            provider: provider.map(str::to_owned),
            model: model.map(str::to_owned),
            input_tokens,
            output_tokens,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
        }
    };
    let mut answer = result(true, Some("fine"));
    answer.strategy = ConsensusStrategy::ReExecute;
    answer.usages = Some(vec![
        entry(None, None, 120.0, 30.0),
        // The second call was served by a paid fallback: billed as such.
        entry(Some("claude"), Some("claude-sonnet-5"), 200.0, 10.0),
    ]);
    let mut params = base_params(answer);
    params.review_assignment = Some(assignment(Some("deepseek-flash")));

    let seen = with_usage(params);
    let seen: Vec<(String, Option<String>, f64, f64)> = seen
        .borrow()
        .iter()
        .map(|e| {
            (
                e.provider.clone(),
                e.model.clone(),
                e.input_tokens,
                e.output_tokens,
            )
        })
        .collect();
    assert_eq!(seen.len(), 2);
    assert!(seen.contains(&(
        "opencode".to_owned(),
        Some("deepseek-flash".to_owned()),
        120.0,
        30.0
    )));
    assert!(seen.contains(&(
        "claude".to_owned(),
        Some("claude-sonnet-5".to_owned()),
        200.0,
        10.0
    )));
}

#[test]
fn and_a_verdict_without_usage_books_nothing_guard() {
    assert!(with_usage(base_params(disagreement())).borrow().is_empty());
}

#[test]
fn returns_the_disagreement_so_the_caller_can_act_on_it_not_advisory_only() {
    run(async {
        let verdict = run_consensus_verification(base_params(disagreement()))
            .await
            .unwrap();
        assert_eq!(
            verdict,
            Some(ConsensusVerdict {
                agreed: false,
                reasoning: Some(js("The delete targets the wrong directory")),
            })
        );
    });
}

#[test]
fn returns_agreement_verdicts_too() {
    run(async {
        let verdict = run_consensus_verification(base_params(result(true, None)))
            .await
            .unwrap();
        assert!(verdict.unwrap().agreed);
    });
}
