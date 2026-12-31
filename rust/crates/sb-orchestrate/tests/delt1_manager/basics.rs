//! `delegate()` sync.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agents::multi::delegation::delegation_types::ModelTier;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunStatus, WorkerUsageEvent};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value;
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceLeaseRequest;

use super::*;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationStart;
use sb_orchestrate::agents::multi::delegation::delegation_manager::LeaseSource;

#[test]
fn hands_the_parents_authorized_paths_down_to_the_sub_agent() {
    run(async || {
        let w = world();
        let manager = w.manager(|_| {});
        let mut request = review();
        request.tool_context.user_authorized_paths =
            Some(vec!["/srv/handoff/orbital-survey-brief.pdf".to_owned()]);
        manager.delegate(request).await.unwrap();

        let seeded = w.seeded.borrow();
        assert_eq!(seeded.len(), 1, "the worker was handed nothing");
        assert!(seeded[0].0.starts_with("delegation-"));
        assert_eq!(seeded[0].1, ["/srv/handoff/orbital-survey-brief.pdf"]);
    });
}

#[test]
fn hands_down_nothing_when_the_parent_held_nothing() {
    run(async || {
        let w = world();
        w.manager(|_| {}).delegate(review()).await.unwrap();
        assert!(w.seeded.borrow().iter().all(|(_, paths)| paths.is_empty()));
    });
}

#[test]
fn drops_the_delegates_entry_from_the_shared_store_when_the_run_ends() {
    run(async || {
        let w = world();
        let store = Rc::new(RefCell::new(
            sb_security::security::user_authorized_paths::AuthorizedStore::new(),
        ));
        store
            .borrow_mut()
            .insert("chat-parent".to_owned(), vec!["/a/gdd.docx".to_owned()]);
        let shared = store.clone();
        let manager = w.manager(|o| o.authorized_paths_store = Some(shared));
        let during = Rc::new(RefCell::new(None));
        let (seen, shared) = (during.clone(), store.clone());
        w.run_with(script(move |call| {
            *seen.borrow_mut() = shared.borrow().get(&call.request.chat_id).cloned();
            async move {
                call.say("done").await;
                Ok(completed("done"))
            }
        }));
        let mut request = review();
        request.tool_context.user_authorized_paths = Some(vec!["/a/gdd.docx".to_owned()]);
        manager.delegate(request).await.unwrap();

        assert_eq!(*during.borrow(), Some(vec!["/a/gdd.docx".to_owned()]));
        let keys: Vec<String> = store.borrow().keys().cloned().collect();
        assert_eq!(keys, ["chat-parent"]);
        assert_eq!(w.disposed.get(), 1);
    });
}

#[test]
fn hands_streaming_enabled_to_the_delegates_orchestrator_n_3() {
    run(async || {
        let w = world();
        let manager = w.manager(|o| o.streaming_enabled = Some(false));
        manager.delegate(review()).await.unwrap();
        assert_eq!(w.made.borrow()[0].streaming_enabled, Some(false));
    });
}

#[test]
fn spawns_a_sub_agent_and_returns_captured_result() {
    run(async || {
        let w = world();
        let result = w.manager(|_| {}).delegate(review()).await.unwrap();
        assert_eq!(result.content, JsString::from(DONE));
        assert_eq!(result.metadata.tier, ModelTier::Cheap);
        assert!(!result.metadata.escalated);
    });
}

/// Asks the sub-agent's own provider once, so that the network shows what was built.
pub(super) fn asks_its_provider() -> Script {
    script(|call| async move {
        let provider = call
            .options
            .provider_manager
            .get_provider(&call.request.chat_id)?;
        provider
            .chat(&"sys".into(), Vec::new(), Vec::new(), None)
            .await?;
        Ok(completed("done"))
    })
}

#[test]
fn threads_provider_base_urls_into_the_delegated_sub_agent_provider() {
    run(async || {
        let w = world();
        w.run_with(asks_its_provider());
        let manager = w.manager(|o| {
            o.provider_base_urls = Some(vec![(
                "deepseek".to_owned(),
                "https://test.example/go/v1".to_owned(),
            )]);
        });
        manager.delegate(review()).await.unwrap();
        assert_eq!(
            w.sink.0.borrow()[0],
            (
                "https://test.example/go/v1/chat/completions".to_owned(),
                "deepseek-chat".to_owned()
            )
        );
    });
}

fn blocked(text: &'static str, summary: &'static str, reason: &'static str) -> Script {
    script(move |_| async move {
        let mut result = answer(TerminalStatus::Blocked, text);
        result.final_summary = summary.into();
        result.reason = Some(reason.to_owned());
        Ok(result)
    })
}

#[test]
fn returns_blocked_delegated_worker_results_without_throwing() {
    run(async || {
        let w = world();
        w.run_with(blocked(
            "Checkpoint from delegated worker",
            "Need a different diagnosis path",
            "Need a different diagnosis path",
        ));
        let result = w
            .manager(|_| {})
            .delegate(request("analysis", "Analyze the repeated verifier loop"))
            .await
            .unwrap();
        assert_eq!(
            result.worker_result.unwrap().status,
            WorkerRunStatus::Blocked
        );
        assert_eq!(
            result.content,
            JsString::from("Checkpoint from delegated worker")
        );
    });
}

#[test]
fn records_a_blocked_worker_as_blocked_not_as_a_successful_completion() {
    run(async || {
        let w = world();
        w.run_with(blocked(
            "Stopped: epoch budget exhausted",
            "stuck",
            "epoch-budget-exhausted",
        ));
        w.manager(|_| {})
            .delegate(request("analysis", "Analyze the loop"))
            .await
            .unwrap();
        assert_eq!(w.history()[0].status, "blocked");
        assert_eq!(w.completed_events(), [false]);
    });
}

#[test]
fn round_trips_a_completed_delegated_worker_result_through_the_runner_seam_step_2_success_path() {
    run(async || {
        let w = world();
        w.run_with(script(|_| async {
            Ok(completed(
                "The verifier loop is caused by a stale fingerprint",
            ))
        }));
        let result = w
            .manager(|_| {})
            .delegate(request("analysis", "Analyze the repeated verifier loop"))
            .await
            .unwrap();
        assert_eq!(
            result.worker_result.unwrap().status,
            WorkerRunStatus::Completed
        );
        assert_eq!(
            result.content,
            JsString::from("The verifier loop is caused by a stale fingerprint")
        );
    });
}

#[test]
fn caps_the_sub_agent_run_at_one_epoch_so_its_max_iterations_is_the_whole_budget() {
    run(async || {
        let w = world();
        let epochs = Rc::new(Cell::new(None));
        let seen = epochs.clone();
        w.run_with(script(move |call| {
            seen.set(call.request.max_epochs);
            async { Ok(completed("done")) }
        }));
        w.manager(|_| {})
            .delegate(request("code_review", "Review Telescope.cs"))
            .await
            .unwrap();
        assert_eq!(w.made.borrow()[0].max_iterations, Some(10.0));
        assert_eq!(epochs.get(), Some(1.0));
    });
}

/// A lease source that only counts.
struct Counting(Rc<Cell<usize>>);

impl LeaseSource for Counting {
    fn acquire_lease(
        &self,
        _: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        self.0.set(self.0.get() + 1);
        Box::pin(async { Err(AppError::new("no lease here")) })
    }
    fn dispose(&self) -> LocalFuture<'static, ()> {
        Box::pin(async {})
    }
}

#[test]
fn refuses_a_delegation_whose_type_keeps_timing_out_at_the_cap_before_any_lease_is_taken() {
    run(async || {
        let w = world();
        for i in 0..3 {
            let id = w
                .log
                .start(&DelegationStart {
                    parent_agent_id: PARENT.to_owned(),
                    sub_agent_id: format!("dead-{i}"),
                    r#type: "code_review".to_owned(),
                    model: "m".to_owned(),
                    tier: "cheap".to_owned(),
                    depth: 0.0,
                })
                .unwrap();
            w.log.timeout(id, Some(600_000.0), None).unwrap();
        }
        let acquired = Rc::new(Cell::new(0));
        let leases = Rc::new(Counting(acquired.clone()));
        let manager = w.manager(|o| o.workspace_lease_manager = Some(leases));
        let error = refused(manager.delegate(review()).await);
        assert!(
            error.contains("refused: its last 3 runs all timed out"),
            "{error}"
        );
        assert_eq!(acquired.get(), 0);
        assert!(w.history().iter().all(|e| e.status != "running"));
    });
}

#[test]
fn logs_start_complete_in_delegation_log() {
    run(async || {
        let w = world();
        w.manager(|_| {}).delegate(review()).await.unwrap();
        let entries = w.history();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].parent_agent_id, PARENT);
        assert_eq!(entries[0].status, "completed");
        assert_eq!(entries[0].r#type, "code_review");
    });
}

#[test]
fn emits_delegation_started_and_delegation_completed_events() {
    run(async || {
        let w = world();
        w.manager(|_| {}).delegate(review()).await.unwrap();
        let events = w.events.borrow();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, LearningEvent::DelegationStarted(_)))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, LearningEvent::DelegationCompleted(_)))
        );
    });
}

#[test]
fn deducts_cost_from_parent_budget_via_agent_budget_tracker() {
    run(async || {
        let w = world();
        w.manager(|_| {}).delegate(review()).await.unwrap();
        let rows = w.budget_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].get("agent_id").and_then(Value::as_str),
            Some(&JsString::from(PARENT))
        );
    });
}

#[test]
fn bills_the_parent_for_the_sub_agents_measured_token_usage_not_a_wall_clock_guess() {
    run(async || {
        let w = world();
        w.run_with(script(|call| async move {
            if let Some(on_usage) = &call.request.on_usage {
                on_usage(WorkerUsageEvent {
                    provider: "claude".to_owned(),
                    model: Some("claude-opus-4-6-20250514".to_owned()),
                    input_tokens: 800_000.0,
                    output_tokens: 20_000.0,
                    cache_creation_input_tokens: None,
                    cache_read_input_tokens: None,
                })
                .unwrap();
            }
            Ok(completed("done"))
        }));
        let result = w
            .manager(|_| {})
            .delegate(request("premium_task", "Design the module"))
            .await
            .unwrap();

        let rows = w.budget_rows();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        let number = |key: &str| row.get(key).and_then(Value::as_number).unwrap();
        assert_eq!(
            row.get("agent_id").and_then(Value::as_str),
            Some(&JsString::from(PARENT))
        );
        assert_eq!(number("tokens_in"), 800_000.0);
        assert_eq!(number("tokens_out"), 20_000.0);
        assert_eq!(
            row.get("model").and_then(Value::as_str),
            Some(&JsString::from("claude-opus-4-6-20250514"))
        );
        let measured = estimate_cost_with_cache(
            &CacheableTokenUsage {
                input_tokens: 800_000.0,
                output_tokens: 20_000.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                model: None,
            },
            "claude",
        );
        assert!((number("cost_usd") - measured).abs() < 1e-6);
        assert!(number("cost_usd") > 1.0);
        assert!((result.metadata.cost_usd - measured).abs() < 1e-6);
        // Both engine paths carry the sink.
        assert!(w.made.borrow()[0].on_usage.is_some());
    });
}
