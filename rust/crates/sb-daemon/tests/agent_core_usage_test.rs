//! `agent-core-usage.test.ts`.

#![allow(clippy::unwrap_used)]

mod agent_core_support;

use agent_core_support::rig::{Rig, Setup, block, obs, once, run};
use sb_daemon::agent_core::observation_types::ObservationSource;
use sb_testkit::tests::helpers::usage_ledger_harness::{install_usage_ledger_harness, usage};
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

#[test]
fn one_ticks_reasoning_reply_reaches_the_counters_and_books_one_ledger_row_under_daemon() {
    // The rate limiter logs what it records; the original mocks the logger.
    let dir = sb_replay::TempDir::new().unwrap();
    let log = dir.join("daemon.log");
    sb_log::logger::create_logger_with_console("error", &log, Box::new(std::io::sink())).unwrap();
    run(async {
        let harness = install_usage_ledger_harness().unwrap();
        let rig = Rig::new(Setup {
            sources: vec![once(vec![obs(
                ObservationSource::Build,
                "Build broken: 2 compile errors",
                90.0,
            )])],
            provider: "deepseek",
            ..Setup::default()
        });
        rig.llm.says_text(&block(
            r#"{"action":"wait","reasoning":"nothing needs doing yet"}"#,
        ));
        *rig.llm.usage.borrow_mut() = Some(usage(2600.0, 150.0));
        rig.tick().await;

        assert_eq!(rig.llm.calls(), 1);
        let counted = harness.counted();
        assert_eq!(
            (counted.input, counted.output, counted.daily_tokens),
            (2600.0, 150.0, 2750.0)
        );
        let booked = harness.booked();
        assert_eq!(booked.len(), 1);
        let row = &booked[0];
        assert_eq!(row.source.as_str(), "daemon");
        assert_eq!(
            row.metadata.trigger_name.as_deref(),
            Some("agent-core-reasoning")
        );
        assert_eq!(row.metadata.tokens_in, Some(2600.0));
        assert_eq!(row.metadata.tokens_out, Some(150.0));
        assert!(row.amount > 0.0);
        let priced = CacheableTokenUsage {
            input_tokens: 2600.0,
            output_tokens: 150.0,
            ..CacheableTokenUsage::default()
        };
        assert_eq!(row.amount, estimate_cost_with_cache(&priced, "deepseek"));
        harness.uninstall();
    });
}
