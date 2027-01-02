//! `src/learning/chains/chain-synthesizer-usage.test.ts`, over the real process ledger of
//! `sb-testkit`'s usage harness.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::rc::Rc;

use lrn4_mock::*;
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_contracts::learning::chains::chain_types::CandidateChain;
use sb_learning::learning::chains::ChainSynthesizer;
use sb_testkit::tests::helpers::usage_ledger_harness::{Counted, install_usage_ledger_harness};

mod chainsynthesizer_bills_the_synthesis_call_task_71 {
    use crate::*;

    #[test]
    fn a_synthesis_reply_with_usage_reaches_the_counters_and_books_one_ledger_row_under_daemon() {
        run(async {
            let harness = install_usage_ledger_harness().unwrap();
            let mut provider = Provider::new(&[r#"{"name":"weather_report",
              "description":"Fetches the weather and formats it as a short report",
              "parameterMappings":[],"inputSchema":{"type":"object"}}"#]);
            provider.name = "deepseek".to_owned();
            provider.usage = (1900.0, 310.0);
            let provider = Rc::new(provider);
            let synthesizer = ChainSynthesizer::new(
                Rc::new(Storage::default()),
                Rc::new(Registry::with(|_, _| ok("ok"))),
                Rc::new(Bus::default()),
                config(|_| {}),
            );
            synthesizer.set_provider(provider.clone());

            let tools = synthesizer
                .synthesize(vec![CandidateChain {
                    tool_names: vec!["fetch_weather".to_owned(), "format_report".to_owned()],
                    occurrences: 5.0,
                    success_count: 5.0,
                    sample_steps: Vec::new(),
                    key: "fetch_weather,format_report".to_owned(),
                }])
                .await
                .unwrap();
            harness.uninstall();

            assert_eq!(tools.len(), 1);
            assert_eq!(provider.asked.borrow().len(), 1);
            assert_eq!(
                harness.counted(),
                Counted {
                    input: 1900.0,
                    output: 310.0,
                    daily_tokens: 2210.0
                }
            );
            let booked = harness.booked();
            assert_eq!(booked.len(), 1);
            let (amount, source, metadata) =
                (&booked[0].amount, &booked[0].source, &booked[0].metadata);
            assert_eq!(*source, BudgetSource::Daemon);
            assert_eq!(metadata.trigger_name.as_deref(), Some("chain-synthesis"));
            assert_eq!(metadata.tokens_in, Some(1900.0));
            assert_eq!(metadata.tokens_out, Some(310.0));
            assert!(*amount > 0.0);
            let price = estimate_cost_with_cache(
                &CacheableTokenUsage {
                    input_tokens: 1900.0,
                    output_tokens: 310.0,
                    ..CacheableTokenUsage::default()
                },
                "deepseek",
            );
            assert_eq!(*amount, price);
        });
    }
}
