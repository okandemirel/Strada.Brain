//! The `queueNoticeCooldowns` leak case of `message-router.test.ts`, which reads the map
//! itself and so lives inside the crate.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, ProgressSink};
use sb_contracts::tasks::types::{Task, TaskCommand};
use sb_contracts::traits::CommandGate;
use sb_js::JsString;
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_records::tasks::task_storage::TaskStorage;
use sb_rt::AbortSignal;
use sb_sqlite::Db;
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use super::{MessageRouter, MessageRouterOptions, PendingTaskBatch};
use crate::tasks::task_manager::TaskManager;

struct Quiet;

#[async_trait::async_trait(?Send)]
impl IChannelSender for Quiet {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }

    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl IBackgroundExecutor for Quiet {
    fn enqueue(&self, _: Task, _: AbortSignal, _: ProgressSink) -> Result<(), AppError> {
        Ok(())
    }

    fn pause_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }

    fn resume_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }

    fn is_conversation_paused(&self, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
}

#[async_trait::async_trait(?Send)]
impl CommandGate for Quiet {
    async fn command_gate(
        &self,
        _: ChatCaller,
        _: TaskCommand,
        _: Vec<sb_js::JsString>,
    ) -> Result<bool, AppError> {
        Ok(true)
    }

    async fn handle(
        &self,
        _: String,
        _: TaskCommand,
        _: Vec<sb_js::JsString>,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }

    async fn handle_object_member(
        &self,
        _: String,
        _: &'static str,
        _: Vec<sb_js::JsString>,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }

    async fn try_handle_implicit_recovery(
        &self,
        _: String,
        _: JsString,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<bool, AppError> {
        Ok(false)
    }
}

#[test]
fn bounds_queue_notice_cooldowns_and_clears_it_on_dispose() {
    let dir = sb_replay::TempDir::new().unwrap();
    let path = dir.join("tasks.db");
    sb_rt::run(async move {
        let db = Db::spawn().unwrap();
        let storage = Rc::new(TaskStorage::new(db.clone(), path));
        storage.initialize().unwrap();
        let tasks = TaskManager::new(storage, Rc::new(Quiet), None);
        let chat_work: ChatWork =
            Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())));
        let router = MessageRouter::new(
            tasks,
            Rc::new(Quiet),
            Some(Rc::new(Quiet)),
            &[],
            MessageRouterOptions {
                burst_window_ms: 25.0,
                max_burst_messages: 8.0,
                metrics: None,
            },
            chat_work,
        );
        // Far more distinct conversations than the cap of 500.
        for i in 0..600 {
            let message = IncomingMessage {
                channel_type: ChannelType::Cli,
                chat_id: "chat-1".to_owned(),
                conversation_id: None,
                monitor_scope: None,
                user_id: "user-1".to_owned(),
                text: JsString::from("queued"),
                attachments: None,
                reply_to: None,
                reply_token: None,
                timestamp: 0.0,
            };
            let batch = PendingTaskBatch {
                conversation_key: format!("conv-{i}"),
                chat_id: "chat-1".to_owned(),
                channel_type: "cli".to_owned(),
                messages: vec![message],
                timer: None,
            };
            router.clone().send_burst_or_queue_notice(batch, true).await;
        }
        let size = router.queue_notice_cooldowns.borrow().len();
        // Which also holds it under the 600 inserted.
        assert!(size <= 500, "{size}");
        router.dispose();
        assert_eq!(router.queue_notice_cooldowns.borrow().len(), 0);
    })
    .unwrap();
}
