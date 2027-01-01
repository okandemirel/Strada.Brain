//! What the portal's campaign card is told.

use std::any::Any;
use std::rc::Rc;

use sb_acceptance::campaign::build_status::{BuildStatusInput, build_build_status};
use sb_campaign::campaign::campaign_manager::CampaignManager;
use sb_contracts::AppError;
use sb_daemon::daemon::real_tree_guardian::RealTreeGuardian;
use sb_rt::{start, yield_now};

pub(super) fn status_provider(
    campaign: Option<Rc<CampaignManager>>,
    guardian: Option<Rc<RealTreeGuardian>>,
    project_root: String,
) -> Rc<dyn Any> {
    let provider: sb_web::channels::web::channel::BuildStatusProvider =
        Rc::new(move |measure: bool| {
            let campaign = campaign.clone();
            let guardian = guardian.clone();
            let project_root = project_root.clone();
            Box::pin(async move {
                let status = start(build_build_status(BuildStatusInput {
                    campaign: match &campaign {
                        Some(manager) => manager
                            .describe_status(None)
                            .map_err(sb_campaign::Error::into_app)?,
                        None => None,
                    },
                    guardian: guardian.as_ref().map(|guardian| guardian.snapshot()),
                    project_root: Some(project_root),
                    measure,
                    // Read from its row on every status, so a restarted daemon serves the same
                    // package.
                    delivery_packages: campaign
                        .as_ref()
                        .map(|manager| manager.describe_delivery_packages(None, None)),
                    measurer: None,
                    now: None,
                }));
                // `async (..) => buildBuildStatus(..)`: the returned promise is taken up a tick
                // later.
                yield_now().await;
                let status = status
                    .await
                    .map_err(|error| AppError::new(error.message.to_string()))?;
                Ok(status.to_value())
            })
        });
    Rc::new(provider)
}
