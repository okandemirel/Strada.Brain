//! `tests/integration/model-selection-wiring.test.ts`: the whole application boots, and what it
//! hands the probe scheduler is read.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_app::core::test_edges;
use sb_providers::agents::providers::provider_model_catalog::created_catalogs;
use sb_providers::agents::providers::selection::probe_scheduler::scheduler_catalogs;
use sb_providers::agents::providers::selection::roster_view::read_roster_view;
use sb_testkit::tests::helpers::golden_run_edges::scripted_provider_registry;
use sb_testkit::tests::helpers::golden_run_harness::{GoldenRequest, golden_test, run_golden};

#[test]
fn hands_the_scheduler_the_shared_budget_manager_and_the_served_catalog_and_stops_it_at_shutdown() {
    golden_test(
        "hands_the_scheduler_the_shared_budget_manager_and_the_served_catalog_and_stops_it_at_shutdown",
        || async {
            scripted_provider_registry();
            let run = run_golden(GoldenRequest {
                name: "model-selection".to_owned(),
                request: "hello".to_owned(),
                script: Vec::new(),
                chain: None,
                heartbeat_after_ms: None,
                settled: Rc::new(|_, _| true),
            })
            .await
            .unwrap();

            let (budgets, wired) = test_edges::budgets();
            assert_eq!(budgets.len(), 1);
            let catalogs = created_catalogs();
            assert_eq!(catalogs.len(), 1);
            assert_eq!(wired, budgets);
            assert_eq!(scheduler_catalogs(), catalogs);
            assert!(
                run.logged
                    .iter()
                    .any(|line| line.message.contains("Model selection"))
            );
            // Shutdown removed the dashboard reader.
            assert!(read_roster_view().unwrap().is_none());
        },
    );
}
