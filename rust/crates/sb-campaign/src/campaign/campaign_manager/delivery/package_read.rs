//! `report`: one specific package revision, for a reviewer following a link. Nothing calls
//! it; it is kept whole in this file so that it can be removed by itself.

use sb_acceptance::campaign::delivery_package::StoredDeliveryPackage;

use super::super::CampaignManager;

impl CampaignManager {
    pub fn read_delivery_package(
        &self,
        campaign_id: &str,
        revision: Option<f64>,
    ) -> Option<StoredDeliveryPackage> {
        let store = self.package_store()?;
        let read = match revision {
            None => store.latest(campaign_id),
            Some(revision) => store.get(campaign_id, revision),
        };
        read.ok().flatten()
    }
}
