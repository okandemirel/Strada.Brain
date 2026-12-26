//! `src/campaign/campaign-billing.test.ts`. The process ledger is the stand-in of
//! `common/ledger.rs`. `CampaignPlanner` is a later unit and `StyleAnalysis` is above this crate: a stand-in caller
//! makes the one call each makes, billed the way each bills it. That the real callers do bill so
//! is theirs to show (`StyleAnalysis`: `sb-unity/tests/style_analysis_usage.rs`).

#![allow(clippy::unwrap_used)]

mod common;

use std::future::Future;
use std::rc::Rc;

use common::ledger::*;
use common::logs;
use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, billed_chat, billed_stream_or_chat_text,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::campaign::campaign_billing::{
    campaign_billing, for_campaign, planning_billing, style_analysis_billing,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, StreamOrChatMode};
use sb_rt::{sleep, start, try_all};

const OUTSIDE: &str =
    "Campaign-level call made outside a campaign — its cost is booked to no campaign";

fn run(test: impl Future<Output = ()> + 'static) {
    logs::init();
    sb_rt::run(test).unwrap();
}

// ── campaignBilling names the campaign in scope ──

#[test]
fn inside_forcampaign_the_billing_carries_the_campaign_outside_it_is_the_base_and_that_is_logged() {
    logs::init();
    let mut expected = planning_billing();
    expected.campaign_id = Some("cmp_tide".to_owned());
    assert_eq!(
        for_campaign("cmp_tide", || campaign_billing(planning_billing())),
        expected
    );
    // By message alone: nothing else in this binary logs it.
    assert!(logs::metas(OUTSIDE).is_empty());

    assert_eq!(campaign_billing(planning_billing()), planning_billing());
    assert_eq!(
        logs::metas(OUTSIDE),
        [logs::object(&[("purpose", "campaign-planning")])]
    );
}

#[test]
fn two_campaigns_working_at_once_each_keep_their_own_across_awaits() {
    run(async {
        let works = ["cmp_tide", "cmp_reef"]
            .into_iter()
            .enumerate()
            .map(|(i, id)| {
                for_campaign(id, || {
                    start(async move {
                        sleep(5.0 * (2 - i) as f64).await;
                        Ok::<_, ()>(campaign_billing(style_analysis_billing()).campaign_id)
                    })
                })
            })
            .collect::<Vec<_>>();
        let seen = try_all(works).await.unwrap();
        assert_eq!(
            seen,
            [Some("cmp_tide".to_owned()), Some("cmp_reef".to_owned())]
        );
    });
}

// ── the process ledger writes the campaign on the row ──

#[test]
fn an_ownerless_call_naming_a_campaign_books_its_row_with_that_campaignid_one_naming_none_books_none()
 {
    run(async {
        let harness = Harness::install();
        let call = |billing: OwnerlessBilling| {
            billed_chat(
                Scripted::new("deepseek", vec![reply("ok", 800.0, 90.0)]),
                ProviderCallBilling::Ownerless(billing),
                text("s"),
                messages(),
                Vec::new(),
                None,
            )
        };
        call(OwnerlessBilling {
            purpose: "campaign-planning".to_owned(),
            ownerless: BudgetSource::Chat,
            campaign_id: Some("cmp_tide".to_owned()),
            served: None,
        })
        .await
        .unwrap();
        call(OwnerlessBilling {
            purpose: "session-summary".to_owned(),
            ownerless: BudgetSource::Daemon,
            campaign_id: None,
            served: None,
        })
        .await
        .unwrap();

        let booked = harness.booked.borrow();
        assert_eq!(booked.len(), 2);
        assert_eq!(
            booked[0].metadata.trigger_name.as_deref(),
            Some("campaign-planning")
        );
        assert_eq!(booked[0].metadata.campaign_id.as_deref(), Some("cmp_tide"));
        assert_eq!(booked[1].metadata.campaign_id, None);
    });
}

// ── the real callers bill the campaign in scope ──

/// What the planner and the style analysis do with their provider.
async fn ask(provider: Rc<dyn IAIProvider>, base: fn() -> OwnerlessBilling) {
    billed_stream_or_chat_text(
        provider,
        ProviderCallBilling::Ownerless(campaign_billing(base())),
        text("Plan it."),
        text("# Tide Courier"),
        None,
        Some(StreamOrChatMode {
            streaming: Some(false),
        }),
    )
    .await
    .unwrap();
}

fn booked_to(campaign: &'static str, base: fn() -> OwnerlessBilling, trigger: &'static str) {
    run(async move {
        let harness = Harness::install();
        let provider = Scripted::new("deepseek", vec![reply("{}", 1200.0, 340.0)]);

        for_campaign(campaign, || start(ask(provider, base))).await;

        let booked = harness.booked.borrow();
        assert_eq!(booked.len(), 1);
        assert_eq!(booked[0].metadata.trigger_name.as_deref(), Some(trigger));
        assert_eq!(booked[0].metadata.campaign_id.as_deref(), Some(campaign));
    });
}

#[test]
fn a_planner_call_inside_forcampaign_books_its_row_to_that_campaign() {
    booked_to("cmp_tide", planning_billing, "campaign-planning");
}

#[test]
fn a_style_analysis_inside_forcampaign_books_its_row_to_that_campaign() {
    booked_to("cmp_reef", style_analysis_billing, "style-analysis");
}
