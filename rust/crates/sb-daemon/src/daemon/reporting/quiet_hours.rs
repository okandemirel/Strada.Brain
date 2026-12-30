//! `daemon/reporting/quiet-hours.ts`: non-critical notifications are buffered in daemon.db during
//! the quiet hours and drained together when they end.

use std::rc::Rc;

use sb_contracts::config::subsystem_config_types::{QuietHoursConfig, UrgencyLevel};
use sb_contracts::daemon::reporting::notification_types::{
    BufferedNotification, NotificationPayload, URGENCY_ORDER,
};
use sb_js::date::{local_fields, time_clip, time_zone};
use sb_js::jsre::{ErrorKind, JsError};
use sb_records::daemon::daemon_storage::{BufferInsert, DaemonStorage};
use sb_rt::date_now;

use crate::daemon::error::DaemonError;

/// `URGENCY_ORDER[level]`.
pub(crate) fn urgency_order(level: UrgencyLevel) -> f64 {
    URGENCY_ORDER
        .iter()
        .find(|(known, _)| *known == level)
        .map_or(f64::NAN, |(_, order)| *order)
}

fn range_error(message: String) -> DaemonError {
    DaemonError::Js(JsError {
        kind: ErrorKind::RangeError,
        message,
    })
}

pub struct QuietHoursManager {
    config: QuietHoursConfig,
    storage: Rc<DaemonStorage>,
}

impl QuietHoursManager {
    pub fn new(config: QuietHoursConfig, storage: Rc<DaemonStorage>) -> Self {
        QuietHoursManager { config, storage }
    }

    /// `isQuietHours(now?)`; `now` is a `Date`'s milliseconds.
    pub fn is_quiet_hours(&self, now: Option<f64>) -> Result<bool, DaemonError> {
        if !self.config.enabled {
            return Ok(false);
        }
        let hour = self.local_hour(now.unwrap_or_else(date_now))?;
        let (start, end) = (self.config.start_hour, self.config.end_hour);
        Ok(if start > end {
            // Overnight range: 22:00-08:00.
            hour >= start || hour < end
        } else {
            hour >= start && hour < end
        })
    }

    pub fn should_bypass(&self, level: UrgencyLevel) -> bool {
        level == UrgencyLevel::Critical
    }

    /// Keeps the notification for later, then cuts the buffer to its size, high and critical
    /// protected.
    pub fn buffer_notification(
        &self,
        notification: &NotificationPayload,
    ) -> Result<(), DaemonError> {
        let owner = |id: &Option<String>| id.clone().filter(|id| !id.is_empty());
        self.storage.insert_notification_buffer(&BufferInsert {
            urgency: notification.level,
            title: notification.title.clone(),
            message: notification.message.clone(),
            action_hint: notification.action_hint.clone(),
            source_event: notification.source_event.clone(),
            created_at: notification.timestamp,
            // The owner travels with it.
            chat_id: owner(&notification.chat_id),
            channel_type: owner(&notification.channel_type),
        })?;
        self.storage.prune_notification_buffer(
            self.config.buffer_max,
            &[UrgencyLevel::High, UrgencyLevel::Critical],
        )?;
        Ok(())
    }

    /// Empties the buffer: highest urgency first, oldest first within one urgency.
    pub fn drain_buffer(&self) -> Result<Vec<BufferedNotification>, DaemonError> {
        let mut buffered = self.storage.get_buffered_notifications()?;
        self.storage.clear_notification_buffer()?;
        sb_js::sort_by(&mut buffered, |a, b| {
            let urgency = urgency_order(b.urgency) - urgency_order(a.urgency);
            if urgency != 0.0 {
                urgency
            } else {
                a.created_at - b.created_at
            }
        });
        Ok(buffered)
    }

    /// The hour `Intl.DateTimeFormat("en-US", { hour: "numeric", hour12: false })` shows.
    fn local_hour(&self, at: f64) -> Result<f64, DaemonError> {
        let zone = time_zone(&self.config.timezone).ok_or_else(|| {
            range_error(format!(
                "Invalid time zone specified: {}",
                self.config.timezone
            ))
        })?;
        let at = time_clip(at);
        if at.is_nan() {
            return Err(range_error("Invalid time value".to_owned()));
        }
        Ok(local_fields(&zone, at).hours)
    }
}
