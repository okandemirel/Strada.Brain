//! `core/channel-activity-registry.ts`: when each chat was last heard from.

use std::cell::RefCell;

use sb_rt::date_now;

#[derive(Clone, Debug, PartialEq)]
pub struct ChatActivity {
    pub channel_name: String,
    pub chat_id: String,
    pub last_activity: f64,
}

/// Entries older than this are dead.
const DEFAULT_ACTIVITY_WINDOW_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
/// Hard cap on tracked chats.
const DEFAULT_MAX_ENTRIES: usize = 1000;
const STARTUP_GRACE_PERIOD_MS: f64 = 5.0 * 60.0 * 1000.0;

/// Shared between the channels that record and the updater that asks, so it holds its own cell.
pub struct ChannelActivityRegistry {
    /// The `Map`: by `channel:chat`, in the order each key was first set.
    activities: RefCell<Vec<(String, ChatActivity)>>,
    startup_time: f64,
    activity_window_ms: f64,
    max_entries: usize,
}

impl ChannelActivityRegistry {
    pub fn new(
        startup_time: Option<f64>,
        activity_window_ms: Option<f64>,
        max_entries: Option<usize>,
    ) -> Self {
        Self {
            activities: RefCell::default(),
            startup_time: startup_time.unwrap_or_else(date_now),
            activity_window_ms: activity_window_ms.unwrap_or(DEFAULT_ACTIVITY_WINDOW_MS),
            max_entries: max_entries.unwrap_or(DEFAULT_MAX_ENTRIES),
        }
    }

    pub fn record_activity(&self, channel_name: &str, chat_id: &str) {
        let key = format!("{channel_name}:{chat_id}");
        let entry = ChatActivity {
            channel_name: channel_name.to_owned(),
            chat_id: chat_id.to_owned(),
            last_activity: date_now(),
        };
        {
            let mut activities = self.activities.borrow_mut();
            match activities.iter_mut().find(|(k, _)| *k == key) {
                Some((_, slot)) => *slot = entry,
                None => activities.push((key, entry)),
            }
        }
        self.prune();
    }

    /// Drops what is older than the window, then the least recently active beyond the cap.
    fn prune(&self) {
        let cutoff = date_now() - self.activity_window_ms;
        let mut activities = self.activities.borrow_mut();
        // Not `>=`: a cutoff that is not a number drops nothing.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        activities.retain(|(_, a)| !(a.last_activity < cutoff));
        if activities.len() <= self.max_entries {
            return;
        }
        let mut sorted: Vec<(String, f64)> = activities
            .iter()
            .map(|(k, a)| (k.clone(), a.last_activity))
            .collect();
        sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
        let excess = activities.len() - self.max_entries;
        for (key, _) in sorted.into_iter().take(excess) {
            activities.retain(|(k, _)| *k != key);
        }
    }

    pub fn get_last_activity_time(&self) -> f64 {
        self.activities.borrow().iter().fold(0.0, |latest, (_, a)| {
            if a.last_activity > latest {
                a.last_activity
            } else {
                latest
            }
        })
    }

    /// The chats active within the window, the configured one unless another is given.
    pub fn get_active_chat_ids(&self, within_ms: Option<f64>) -> Vec<ChatActivity> {
        let cutoff = date_now() - within_ms.unwrap_or(self.activity_window_ms);
        self.activities
            .borrow()
            .iter()
            .filter(|(_, a)| a.last_activity >= cutoff)
            .map(|(_, a)| a.clone())
            .collect()
    }

    pub fn is_idle(&self, timeout_minutes: f64) -> bool {
        // No update during the startup grace period, or restarts could loop.
        if date_now() - self.startup_time < STARTUP_GRACE_PERIOD_MS {
            return false;
        }
        let last_activity = self.get_last_activity_time();
        if last_activity == 0.0 {
            return true;
        }
        date_now() - last_activity > timeout_minutes * 60.0 * 1000.0
    }
}
