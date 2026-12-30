//! `src/campaign/campaign-planner-usage.test.ts`: every planning call bills the campaign's
//! spend. The process ledger is the stand-in `sb-budget`'s own tests use.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
#[path = "../../sb-budget/tests/common/ledger.rs"]
mod ledger;
#[allow(dead_code)]
#[path = "../../sb-budget/tests/common/logs.rs"]
mod logs;

use std::future::Future;
use std::rc::Rc;

use ledger::{Harness, Scripted, response, usage};
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_campaign::campaign::campaign_planner::{CampaignPlanner, split_gdd_sections};
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;

const PURPOSE: &str = "campaign-planning";
const PROVIDER: &str = "deepseek";

const SMALL_GDD: &str = "# Lantern Moth\n## Gliding\nThe moth glides between lanterns; glide speed stays between 2 and 4 m/s.\n## Hazards\nThe moth loses one life when it touches a thorn.";

const LADDER: &str = r#"{"milestones":[{"title":"Glide and land","prompt":"Build the moth's glide between lanterns, with landing on a lantern and the speed band from the design.","coveredSections":["Gliding"],"deliverables":["scene","moth prefab"]},{"title":"Thorns and lives","prompt":"Add thorn hazards that take one life on touch, the life counter and the game-over screen.","coveredSections":["Hazards"],"deliverables":["thorn prefab"]}],"excluded":[]}"#;

fn long_gdd(sections: usize) -> JsString {
    let body = "The moth rests on a lit lantern to refill its wings. ".repeat(900);
    let all: Vec<String> = (1..=sections)
        .map(|n| {
            format!(
                "## Lantern Garden {n}\nGarden {n} holds {} lanterns. {body}",
                n + 2
            )
        })
        .collect();
    JsString::from(all.join("\n\n").as_str())
}

fn answer(text: &str, input: f64, output: f64) -> ProviderResponse {
    response(text, usage(input, output), None)
}

fn planner(provider: Rc<Scripted>, streaming: Option<bool>) -> CampaignPlanner {
    let provider: Rc<dyn IAIProvider> = provider;
    CampaignPlanner::new(
        Some(provider),
        streaming,
        ProviderHealthRegistry::new(Default::default(), Default::default()),
    )
}

fn run(test: impl Future<Output = ()> + 'static) {
    sb_rt::run(test).unwrap();
}

/// One row per call, in call order; the counters hold the sum.
fn billed_as_campaign_work(harness: &Harness, calls: &[(f64, f64)]) {
    let input: f64 = calls.iter().map(|c| c.0).sum();
    let output: f64 = calls.iter().map(|c| c.1).sum();
    let counted = harness.counted();
    assert_eq!(
        (counted.input, counted.output, counted.daily_tokens),
        (input as u64, output as u64, (input + output) as u64)
    );
    let booked = harness.booked.borrow();
    assert_eq!(booked.len(), calls.len());
    for (row, (input, output)) in booked.iter().zip(calls) {
        let price = estimate_cost_with_cache(
            &CacheableTokenUsage {
                input_tokens: *input,
                output_tokens: *output,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                model: None,
            },
            PROVIDER,
        );
        assert!(price > 0.0);
        assert_eq!(row.source, BudgetSource::Chat);
        assert_eq!(row.metadata.trigger_name.as_deref(), Some(PURPOSE));
        assert_eq!(row.metadata.tokens_in, Some(*input));
        assert_eq!(row.metadata.tokens_out, Some(*output));
        assert!((row.amount - price).abs() < 1e-12);
    }
}

async fn plan(planner: &CampaignPlanner) -> usize {
    let planned = planner
        .plan_milestones(
            &SMALL_GDD.into(),
            Some(&"docs/Moth_GDD.md".into()),
            None,
            None,
        )
        .await
        .unwrap();
    planned.ladder.milestones.len()
}

#[test]
fn a_ladder_call_books_its_tokens_once() {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::streaming(PROVIDER, vec![Ok(answer(LADDER, 1200.0, 340.0))]);
        assert_eq!(plan(&planner(provider.clone(), None)).await, 2);
        assert_eq!(provider.streams.borrow().len(), 1);
        billed_as_campaign_work(&harness, &[(1200.0, 340.0)]);
    });
}

#[test]
fn with_streaming_enabled_false_the_chat_path_bills_the_same_way() {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::new(PROVIDER, vec![Ok(answer(LADDER, 1500.0, 410.0))]);
        assert_eq!(plan(&planner(provider.clone(), Some(false))).await, 2);
        assert_eq!(provider.chats.borrow().len(), 1);
        billed_as_campaign_work(&harness, &[(1500.0, 410.0)]);
    });
}

#[test]
fn briefing_a_long_document_bills_one_row_per_section_call() {
    run(async {
        let harness = Harness::install();
        let gdd = long_gdd(4);
        assert!(gdd.len() > 150_000);
        let expected = split_gdd_sections(&gdd, None, None).unwrap().len();
        assert!(expected > 1);
        let spent: Vec<(f64, f64)> = (0..expected)
            .map(|i| (900.0 + i as f64 * 10.0, 80.0 + i as f64))
            .collect();
        let replies = spent
            .iter()
            .enumerate()
            .map(|(i, (a, b))| Ok(answer(&format!("Brief {i}: lanterns and wings."), *a, *b)))
            .collect();
        let provider = Scripted::new(PROVIDER, replies);
        let planned = planner(provider.clone(), Some(false))
            .gdd_for_planning(&gdd)
            .await
            .unwrap();
        assert!(planned.briefed);
        assert_eq!(provider.chats.borrow().len(), expected);
        billed_as_campaign_work(&harness, &spent);
    });
}

#[test]
fn two_planner_methods_on_one_planner_bill_every_call_between_them() {
    run(async {
        let harness = Harness::install();
        let gdd = long_gdd(4);
        let sections = split_gdd_sections(&gdd, None, None).unwrap().len();
        let mut replies = vec![Ok(answer("A plain answer.", 100.0, 20.0))];
        let mut spent = vec![(100.0, 20.0)];
        for _ in 0..sections {
            replies.push(Ok(answer("A brief.", 700.0, 60.0)));
            spent.push((700.0, 60.0));
        }
        let provider = Scripted::new(PROVIDER, replies);
        let planner = planner(provider.clone(), Some(false));
        planner
            .complete("You answer plainly.", &"Name one lantern.".into())
            .await
            .unwrap();
        planner.gdd_for_planning(&gdd).await.unwrap();
        assert_eq!(provider.chats.borrow().len(), 1 + sections);
        billed_as_campaign_work(&harness, &spent);
    });
}

#[test]
fn a_reply_with_no_usage_books_nothing_and_counts_nothing() {
    logs::init();
    run(async {
        let harness = Harness::install();
        let mut bare = answer("A plain answer.", 0.0, 0.0);
        bare.usage = None;
        let provider = Scripted::new(PROVIDER, vec![Ok(bare)]);
        let text = planner(provider.clone(), Some(false))
            .complete("You answer plainly.", &"Name one lantern.".into())
            .await
            .unwrap();
        assert_eq!(text, "A plain answer.");
        assert_eq!(provider.chats.borrow().len(), 1);
        assert!(harness.booked.borrow().is_empty());
        // By message alone: only this test's reply carries no usage.
        let warned = logs::metas("Provider call usage not measured — nothing billed for this call");
        assert_eq!(warned.len(), 1);
        assert_eq!(logs::text(&warned[0], "purpose").as_deref(), Some(PURPOSE));
        let counted = harness.counted();
        assert_eq!(
            (counted.input, counted.output, counted.daily_tokens),
            (0, 0, 0)
        );
    });
}
