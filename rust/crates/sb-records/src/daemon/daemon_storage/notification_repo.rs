//! The quiet-hours buffer and the notification history.

use sb_contracts::config::subsystem_config_types::UrgencyLevel;
use sb_contracts::daemon::reporting::notification_types::{
    BufferedNotification, NotificationHistoryEntry,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};

use super::{DaemonStorage, Result, js_text, number, optional_text, or_null, text};

const INSERT_BUFFER: &str = "INSERT INTO notification_buffer (urgency, title, message, action_hint, source_event, created_at, chat_id, channel_type)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?)";
const GET_BUFFER: &str = "SELECT * FROM notification_buffer ORDER BY created_at ASC";
const CLEAR_BUFFER: &str = "DELETE FROM notification_buffer";
const DELETE_BUFFER_BY_ID: &str = "DELETE FROM notification_buffer WHERE id = ?";
const INSERT_HISTORY: &str =
    "INSERT INTO notification_history (urgency, title, message, delivered_to, created_at)
       VALUES (?, ?, ?, ?, ?)";
const GET_HISTORY: &str = "SELECT * FROM notification_history ORDER BY created_at DESC LIMIT ?";
const GET_HISTORY_FILTERED: &str =
    "SELECT * FROM notification_history WHERE urgency = ? ORDER BY created_at DESC LIMIT ?";

/// Prepared by `initialize`.
pub(super) const STATEMENTS: [(&str, &str); 7] = [
    ("insertNotifBuffer", INSERT_BUFFER),
    ("getNotifBuffer", GET_BUFFER),
    ("clearNotifBuffer", CLEAR_BUFFER),
    ("deleteNotifBufferById", DELETE_BUFFER_BY_ID),
    ("insertNotifHistory", INSERT_HISTORY),
    ("getNotifHistory", GET_HISTORY),
    ("getNotifHistoryFiltered", GET_HISTORY_FILTERED),
];

#[derive(Clone, Debug)]
pub struct BufferInsert {
    pub urgency: UrgencyLevel,
    pub title: JsString,
    pub message: JsString,
    pub action_hint: Option<JsString>,
    pub source_event: Option<String>,
    pub created_at: f64,
    pub chat_id: Option<String>,
    pub channel_type: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NotificationInsert {
    pub urgency: UrgencyLevel,
    pub title: JsString,
    pub message: JsString,
    pub delivered_to: Vec<String>,
    pub created_at: f64,
}

/// A level the router does not write reads as silent.
fn urgency(row: &Object) -> UrgencyLevel {
    UrgencyLevel::parse(&text(row, "urgency")).unwrap_or(UrgencyLevel::Silent)
}

fn row_to_buffered_notification(row: &Object) -> BufferedNotification {
    let owner = |key| optional_text(row, key).filter(|v| !v.is_empty());
    BufferedNotification {
        id: number(row, "id"),
        urgency: urgency(row),
        title: js_text(row, "title").unwrap_or_default(),
        message: js_text(row, "message").unwrap_or_default(),
        action_hint: js_text(row, "action_hint"),
        source_event: optional_text(row, "source_event"),
        created_at: number(row, "created_at"),
        chat_id: owner("chat_id"),
        channel_type: owner("channel_type"),
    }
}

fn row_to_notification_history(row: &Object) -> Result<NotificationHistoryEntry> {
    let delivered_to = match js_text(row, "delivered_to").filter(|d| !d.is_empty()) {
        Some(written) => match &json::parse_js(&written)? {
            Value::Array(items) => items
                .iter()
                .filter_map(|item| item.as_str().map(JsString::to_string_lossy))
                .collect(),
            _ => Vec::new(),
        },
        None => Vec::new(),
    };
    Ok(NotificationHistoryEntry {
        id: number(row, "id"),
        urgency: urgency(row),
        title: js_text(row, "title").unwrap_or_default(),
        message: js_text(row, "message").unwrap_or_default(),
        delivered_to,
        created_at: number(row, "created_at"),
    })
}

/// `array.slice(0, end)`: how many of `length` items it keeps.
fn slice_end(end: f64, length: usize) -> usize {
    let end = if end.is_nan() { 0.0 } else { end.trunc() };
    let length = length as f64;
    let end = if end < 0.0 {
        (length + end).max(0.0)
    } else {
        end.min(length)
    };
    end as usize
}

impl DaemonStorage {
    pub fn insert_notification_buffer(&self, entry: &BufferInsert) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("insertNotifBuffer", "run")?;
        let params = vec![
            entry.urgency.as_str().into(),
            entry.title.clone().into(),
            entry.message.clone().into(),
            or_null(entry.action_hint.clone()),
            or_null(entry.source_event.as_deref()),
            entry.created_at.into(),
            or_null(entry.chat_id.as_deref()),
            or_null(entry.channel_type.as_deref()),
        ];
        self.run_on(&statement, INSERT_BUFFER, params)?;
        Ok(())
    }

    fn buffer_rows(&self) -> Result<Vec<Object>> {
        self.open_connection()?;
        let statement = self.statement("getNotifBuffer", "all")?;
        self.all_on(&statement, GET_BUFFER, Vec::new())
    }

    /// Oldest first.
    pub fn get_buffered_notifications(&self) -> Result<Vec<BufferedNotification>> {
        Ok(self
            .buffer_rows()?
            .iter()
            .map(row_to_buffered_notification)
            .collect())
    }

    pub fn clear_notification_buffer(&self) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("clearNotifBuffer", "run")?;
        self.run_on(&statement, CLEAR_BUFFER, Vec::new())?;
        Ok(())
    }

    /// Cuts the buffer to `max_size`, oldest first, never dropping a protected level.
    pub fn prune_notification_buffer(
        &self,
        max_size: f64,
        protected_levels: &[UrgencyLevel],
    ) -> Result<()> {
        let all = self.buffer_rows()?;
        let length = all.len() as f64;
        if length <= max_size {
            return Ok(());
        }
        let to_remove = length - max_size;
        let mut removable: Vec<&Object> = all
            .iter()
            .filter(|row| {
                let level = text(row, "urgency");
                !protected_levels.iter().any(|p| p.as_str() == level)
            })
            .collect();
        sb_js::sort_by(&mut removable, |a, b| {
            number(a, "created_at") - number(b, "created_at")
        });
        for row in removable.iter().take(slice_end(to_remove, removable.len())) {
            let statement = self.statement("deleteNotifBufferById", "run")?;
            self.run_on(
                &statement,
                DELETE_BUFFER_BY_ID,
                vec![number(row, "id").into()],
            )?;
        }
        Ok(())
    }

    pub fn insert_notification_history(&self, entry: &NotificationInsert) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("insertNotifHistory", "run")?;
        let delivered_to: Vec<Value> = entry
            .delivered_to
            .iter()
            .map(|to| to.as_str().into())
            .collect();
        let params = vec![
            entry.urgency.as_str().into(),
            entry.title.clone().into(),
            entry.message.clone().into(),
            json::stringify(&Value::Array(delivered_to))?.into(),
            entry.created_at.into(),
        ];
        self.run_on(&statement, INSERT_HISTORY, params)?;
        Ok(())
    }

    /// Newest first, of one level when given.
    pub fn get_notification_history(
        &self,
        limit: f64,
        level_filter: Option<UrgencyLevel>,
    ) -> Result<Vec<NotificationHistoryEntry>> {
        self.open_connection()?;
        let rows = match level_filter {
            Some(level) => {
                let statement = self.statement("getNotifHistoryFiltered", "all")?;
                self.all_on(
                    &statement,
                    GET_HISTORY_FILTERED,
                    vec![level.as_str().into(), limit.into()],
                )?
            }
            None => {
                let statement = self.statement("getNotifHistory", "all")?;
                self.all_on(&statement, GET_HISTORY, vec![limit.into()])?
            }
        };
        rows.iter().map(row_to_notification_history).collect()
    }
}
