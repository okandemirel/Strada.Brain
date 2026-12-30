//! `dashboard/episode-goal-roots.ts`: which goal trees each episode board shows.
//!
//! The monitor lifecycle re-roots a decomposed goal tree under its episode id, while goal
//! storage only knows the tree's own root. The runtime bridge needs the pairing to apply a
//! move made on an episode board. Kept with the workspace bus both are built around.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;

const MAX_EPISODES: usize = 200;
const MAX_GOAL_ROOTS_PER_EPISODE: usize = 16;

#[derive(Default)]
pub struct EpisodeGoalRoots {
    /// Insertion order is recency: `link` re-inserts, eviction drops the oldest.
    by_episode: RefCell<LinkedHashMap<String, Vec<String>>>,
}

impl EpisodeGoalRoots {
    /// Record that `goal_root_id`'s tree is shown on the board `episode_id`.
    pub fn link(&self, episode_id: &str, goal_root_id: &str) {
        if episode_id.is_empty() || goal_root_id.is_empty() || episode_id == goal_root_id {
            return;
        }
        let mut by_episode = self.by_episode.borrow_mut();
        let mut roots = by_episode.get(episode_id).cloned().unwrap_or_default();
        roots.retain(|id| id != goal_root_id);
        roots.insert(0, goal_root_id.to_owned());
        roots.truncate(MAX_GOAL_ROOTS_PER_EPISODE);
        by_episode.remove(episode_id);
        while by_episode.len() >= MAX_EPISODES {
            by_episode.pop_front();
        }
        by_episode.insert(episode_id.to_owned(), roots);
    }

    /// The goal roots shown on `episode_id`'s board, most recent first.
    pub fn goal_roots_of(&self, episode_id: &str) -> Vec<String> {
        let by_episode = self.by_episode.borrow();
        by_episode.get(episode_id).cloned().unwrap_or_default()
    }
}

/// The pairing shared by everything built around `workspace_bus`.
pub fn episode_goal_roots_for(workspace_bus: &WorkspaceBus) -> Rc<EpisodeGoalRoots> {
    workspace_bus.attached()
}
