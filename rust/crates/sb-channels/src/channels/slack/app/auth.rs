//! The message path's allowlists.

use super::lifecycle::SlackChannel;
use crate::channels::slack::commands::allows;

impl SlackChannel {
    /// `refuseActor`, for a confirmation click or a reaction: the refusal to show, or `None` when
    /// the actor is allowed.
    pub(super) fn refuse_actor(
        &self,
        team_id: Option<&str>,
        user_id: Option<&str>,
    ) -> Option<&'static str> {
        if !self.workspace_allowed(team_id.unwrap_or_default()) {
            return Some("This workspace is not authorized to use Strada Brain.");
        }
        if !self.user_allowed(user_id.unwrap_or_default()) {
            return Some("You are not authorized to use Strada Brain.");
        }
        None
    }

    pub(super) fn workspace_allowed(&self, team_id: &str) -> bool {
        let list = self.0.config.allowed_workspaces.as_deref();
        allows(team_id, list.unwrap_or_default())
    }

    pub(super) fn user_allowed(&self, user_id: &str) -> bool {
        let list = self.0.config.allowed_user_ids.as_deref();
        allows(user_id, list.unwrap_or_default())
    }
}
