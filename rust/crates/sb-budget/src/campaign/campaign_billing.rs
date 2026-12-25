//! `campaign/campaign-billing.ts`: who pays for the campaign's own LLM calls, and for which
//! campaign.

use sb_log::get_logger_safe;
use sb_log::logger::Meta;
use sb_rt::{ambient_of, ambient_scope};

use crate::agents::providers::billed_call::OwnerlessBilling;
use crate::budget::budget_types::BudgetSource;

fn chat(purpose: &str) -> OwnerlessBilling {
    OwnerlessBilling {
        purpose: purpose.to_owned(),
        ownerless: BudgetSource::Chat,
        campaign_id: None,
        served: None,
    }
}

/// `PLANNING_BILLING`: the milestone ladder and its planning/coverage calls.
pub fn planning_billing() -> OwnerlessBilling {
    chat("campaign-planning")
}

/// `ACCEPTANCE_AUTHOR_BILLING`.
pub fn acceptance_author_billing() -> OwnerlessBilling {
    chat("acceptance-author")
}

/// `VISUAL_CONFORMANCE_BILLING`.
pub fn visual_conformance_billing() -> OwnerlessBilling {
    chat("visual-conformance")
}

/// `STYLE_ANALYSIS_BILLING`.
pub fn style_analysis_billing() -> OwnerlessBilling {
    chat("style-analysis")
}

struct CampaignInScope(String);

/// Run `work` for campaign `campaign_id`, and what it starts.
pub fn for_campaign<T>(campaign_id: impl Into<String>, work: impl FnOnce() -> T) -> T {
    ambient_scope(CampaignInScope(campaign_id.into()), work)
}

/// `base`, naming the campaign in scope.
pub fn campaign_billing(mut base: OwnerlessBilling) -> OwnerlessBilling {
    match ambient_of::<CampaignInScope>() {
        Some(campaign) => base.campaign_id = Some(campaign.0.clone()),
        None => {
            let mut meta = Meta::new();
            meta.insert("purpose", base.purpose.as_str());
            let _ = get_logger_safe().warn(
                "Campaign-level call made outside a campaign — its cost is booked to no campaign",
                Some(meta),
            );
        }
    }
    base
}
