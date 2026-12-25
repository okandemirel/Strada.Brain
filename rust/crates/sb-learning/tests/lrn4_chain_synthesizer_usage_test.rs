//! `src/learning/chains/chain-synthesizer-usage.test.ts`. The process ledger is agent-core's, a
//! later unit, so a stand-in does what it does with a call no run owns, as far as this test
//! looks: the token totals and the cost-ledger row.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lrn4_mock::*;
use sb_budget::agents::providers::billed_call::{
    ProviderCallBilling, ProviderUsageLedger, ServedUsage, install_provider_usage_ledger,
};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_contracts::AppError;
use sb_contracts::learning::chains::chain_types::CandidateChain;
use sb_learning::learning::chains::ChainSynthesizer;

#[derive(Default)]
struct Ledger {
    input: Cell<f64>,
    output: Cell<f64>,
    /// The rate limiter's daily total.
    daily_tokens: Cell<f64>,
    booked: RefCell<Vec<(f64, BudgetSource, CostMetadata)>>,
}

fn cost(input_tokens: f64, output_tokens: f64, provider: &str) -> f64 {
    estimate_cost_with_cache(
        &CacheableTokenUsage {
            input_tokens,
            output_tokens,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
            model: None,
        },
        provider,
    )
}

impl ProviderUsageLedger for Ledger {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        let usage = &served.usage;
        self.input.set(self.input.get() + usage.input_tokens);
        self.output.set(self.output.get() + usage.output_tokens);
        self.daily_tokens
            .set(self.daily_tokens.get() + usage.input_tokens + usage.output_tokens);
        let ProviderCallBilling::Ownerless(owner) = billing else {
            panic!("chain synthesis is nobody's run");
        };
        self.booked.borrow_mut().push((
            cost(usage.input_tokens, usage.output_tokens, &served.provider),
            owner.ownerless,
            CostMetadata {
                model: Some(served.model.clone().unwrap_or(served.provider.clone())),
                tokens_in: Some(usage.input_tokens),
                tokens_out: Some(usage.output_tokens),
                trigger_name: Some(owner.purpose.clone()),
                campaign_id: owner.campaign_id.clone(),
                ..CostMetadata::default()
            },
        ));
        Ok(())
    }
}

mod chainsynthesizer_bills_the_synthesis_call_task_71 {
    use crate::*;

    #[test]
    fn a_synthesis_reply_with_usage_reaches_the_counters_and_books_one_ledger_row_under_daemon() {
        run(async {
            let ledger: Rc<Ledger> = Rc::default();
            install_provider_usage_ledger(Some(ledger.clone()));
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
            install_provider_usage_ledger(None);

            assert_eq!(tools.len(), 1);
            assert_eq!(provider.asked.borrow().len(), 1);
            assert_eq!((ledger.input.get(), ledger.output.get()), (1900.0, 310.0));
            assert_eq!(ledger.daily_tokens.get(), 2210.0);
            let booked = ledger.booked.borrow();
            assert_eq!(booked.len(), 1);
            let (amount, source, metadata) = &booked[0];
            assert_eq!(*source, BudgetSource::Daemon);
            assert_eq!(metadata.trigger_name.as_deref(), Some("chain-synthesis"));
            assert_eq!(metadata.tokens_in, Some(1900.0));
            assert_eq!(metadata.tokens_out, Some(310.0));
            assert!(*amount > 0.0);
            assert_eq!(*amount, cost(1900.0, 310.0, "deepseek"));
        });
    }
}
