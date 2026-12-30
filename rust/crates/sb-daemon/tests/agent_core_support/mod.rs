//! Doubles for the recorded and ported cases of `agent-core`.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{TaskControl, TaskControlSubmitOptions};
use sb_daemon::agent_core::agent_core_types::{BudgetRefUsage, BudgetTrackerRef};
use sb_js::JsString;
use sb_js::json::Value;

/// The task a double answers with.
pub fn made_task(id: &str, title: impl Into<JsString>, status: TaskStatus) -> Task {
    let mut task = world::task(id.to_owned(), status, None);
    task.title = title.into();
    task
}

#[path = "../common/world.rs"]
pub mod world;

/// chatId, channelType, prompt, origin, workspacePolicy.
pub type Submitted = (String, String, JsString, Option<String>, Option<String>);

/// What a test's task manager was asked, and how it answers.
#[derive(Default)]
pub struct Tasks {
    pub submits: RefCell<Vec<Submitted>>,
    pub lists: RefCell<Vec<String>>,
    pub counts: RefCell<Vec<Vec<String>>>,
    pub known: RefCell<Vec<Task>>,
    pub submit_fails: Cell<bool>,
    pub list_fails: Cell<bool>,
    pub count_fails: Cell<bool>,
    pub status_fails: Cell<bool>,
    pub foreground: Cell<f64>,
    /// The manager has no `countActiveForegroundTasks`.
    pub counts_nothing: Cell<bool>,
    pub made: Cell<usize>,
}

impl Tasks {
    pub fn set_status(&self, id: &str, status: TaskStatus) {
        if let Some(task) = self.known.borrow_mut().iter_mut().find(|t| t.id == id) {
            task.status = status;
        }
    }
}

impl TaskControl for Tasks {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        self.submit_text(chat_id, channel_type, prompt.into(), options)
    }

    fn submit_text(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: JsString,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        let options = options.unwrap();
        self.submits.borrow_mut().push((
            chat_id,
            channel_type,
            prompt.clone(),
            options.origin.map(|o| o.as_str().to_owned()),
            options.workspace_policy,
        ));
        if self.submit_fails.get() {
            return Err(AppError::new("the queue is closed"));
        }
        self.made.set(self.made.get() + 1);
        let title = prompt.slice(0, Some(40));
        let task = made_task(
            &format!("task_{}", self.made.get()),
            title,
            TaskStatus::Pending,
        );
        self.known.borrow_mut().push(task.clone());
        Ok(task)
    }

    fn get_status(&self, id: String) -> Result<Option<Task>, AppError> {
        if self.status_fails.get() {
            return Err(AppError::new("no status"));
        }
        Ok(self.known.borrow().iter().find(|t| t.id == id).cloned())
    }

    fn list_tasks(&self, chat_id: String) -> Result<Vec<Task>, AppError> {
        self.lists.borrow_mut().push(chat_id);
        if self.list_fails.get() {
            return Err(AppError::new("no list"));
        }
        Ok(self.known.borrow().iter().rev().take(10).cloned().collect())
    }

    fn count_active_foreground_tasks(&self, excluded: &[String]) -> Option<Result<f64, AppError>> {
        if self.counts_nothing.get() {
            return None;
        }
        self.counts.borrow_mut().push(excluded.to_vec());
        Some(if self.count_fails.get() {
            Err(AppError::new("no count"))
        } else {
            Ok(self.foreground.get())
        })
    }

    fn list_active_tasks(&self, _: String) -> Result<Vec<Task>, AppError> {
        unreachable!("the loop does not list active tasks")
    }

    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        unreachable!("the loop does not list active tasks")
    }

    fn fail(&self, _: String, _: String) -> Result<(), AppError> {
        unreachable!("the loop fails no task")
    }
}

/// A channel that keeps what it was told to send.
#[derive(Default)]
pub struct Chat {
    pub sends: RefCell<Vec<(String, JsString)>>,
    pub fails: Cell<bool>,
}

impl IChannelCore for Chat {
    fn name(&self) -> String {
        "test".to_owned()
    }
    fn is_healthy(&self) -> bool {
        true
    }
    fn connect<'a, 'b>(&'a self) -> sb_contracts::LocalFuture<'b, Result<(), AppError>>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async { Ok(()) })
    }
    fn disconnect<'a, 'b>(&'a self) -> sb_contracts::LocalFuture<'b, Result<(), AppError>>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async { Ok(()) })
    }
}

impl IChannelReceiver for Chat {
    fn on_message(&self, _: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chat {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.sends
            .borrow_mut()
            .push((chat_id.to_owned(), text.clone()));
        if self.fails.get() {
            return Err(AppError::new("socket closed"));
        }
        Ok(())
    }

    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        unreachable!("only plain text is sent")
    }
}

impl Channel for Chat {}
impl IChannelAdapter for Chat {}

pub struct Budget {
    pub pct: Cell<f64>,
    pub fails: Cell<bool>,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            pct: Cell::new(0.1),
            fails: Cell::new(false),
        }
    }
}

impl BudgetTrackerRef for Budget {
    fn get_usage(&self) -> Result<BudgetRefUsage, AppError> {
        if self.fails.get() {
            return Err(AppError::new("no ledger"));
        }
        Ok(BudgetRefUsage {
            used_usd: 1.0,
            limit_usd: Some(10.0),
            pct: self.pct.get(),
        })
    }
}

/// Every UUID in every string is `<id>`.
pub fn mask(value: &Value) -> Value {
    fn units(s: &JsString) -> JsString {
        let s16 = s.units();
        let hex = |u: u16| {
            u8::try_from(u).is_ok_and(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        let uuid = |at: usize| {
            s16.get(at..at + 36).is_some_and(|w| {
                w.iter().enumerate().all(|(i, &u)| match i {
                    8 | 13 | 18 | 23 => u == u16::from(b'-'),
                    14 => u == u16::from(b'4'),
                    _ => hex(u),
                })
            })
        };
        let mut out = Vec::new();
        let mut at = 0;
        while at < s16.len() {
            if uuid(at) {
                out.extend("<id>".encode_utf16());
                at += 36;
            } else {
                out.push(s16[at]);
                at += 1;
            }
        }
        JsString::from_units(out)
    }
    match value {
        Value::String(s) => Value::String(units(s)),
        Value::Array(items) => Value::Array(items.iter().map(mask).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), mask(v))).collect()),
        other => other.clone(),
    }
}

pub mod rig;
