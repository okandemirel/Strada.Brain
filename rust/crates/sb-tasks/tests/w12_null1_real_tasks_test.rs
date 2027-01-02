//! `fixtures/sb-agent/W12-NULL1/real-tasks.ts`: the chat commands over a real task manager and
//! task storage.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod command_world;

use std::path::PathBuf;
use std::rc::Rc;

use command_world::Trace;
use command_world::services::Stub;
use sb_contracts::AppError;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::CommandGate;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::Outcome;
use sb_sqlite::Db;
use sb_tasks::tasks::command_handler::{CommandHandler, CommandHandlerDeps, CommandHandlerOptions};
use sb_tasks::tasks::task_manager::TaskManager;
use sb_turn::agents::orchestrator_write_gate::ChatWork;

/// An executor that takes a task and does nothing with it.
struct Idle;

impl sb_contracts::tasks::orchestrator_contract::IBackgroundExecutor for Idle {
    fn enqueue(
        &self,
        _: sb_contracts::tasks::types::Task,
        _: sb_rt::AbortSignal,
        _: sb_contracts::tasks::orchestrator_contract::ProgressSink,
    ) -> Result<(), AppError> {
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

fn strings(value: &Value) -> Vec<String> {
    let items = value.as_array().unwrap();
    let text = |v: &Value| v.as_str().unwrap().to_string_lossy();
    items.iter().map(text).collect()
}

#[test]
fn the_commands_over_a_real_manager_replay_equal() {
    let dir = sb_replay::TempDir::new().unwrap();
    let log = dir.join("log");
    sb_log::logger::create_logger_with_console("error", &log, Box::new(std::io::sink())).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/real-tasks.json");
    let cases = sb_replay::load(&fixture).unwrap();
    assert_eq!(cases.len(), 1);
    let case = &cases[0];
    let Outcome::Ok(wanted) = &case.expect else {
        panic!("the original threw");
    };
    let prompts = strings(case.input.get("prompts").unwrap());
    let commands = case
        .input
        .get("commands")
        .unwrap()
        .as_array()
        .unwrap()
        .to_vec();
    let database = dir.join("tasks.db");

    let trace = Trace::new(&log);
    let got = sb_rt::run(async move {
        sb_rt::use_virtual_time();
        sb_rt::shift_wall_clock(1_800_000_000_000.0 - sb_rt::date_now());
        let db = Db::spawn().unwrap();
        let storage = Rc::new(TaskStorage::new(db.clone(), database));
        storage.initialize().unwrap();
        let manager = TaskManager::new(storage, Rc::new(Idle), None);
        let ids: Vec<String> = prompts
            .iter()
            .map(|prompt| {
                let prompt = JsString::from(prompt.as_str());
                let options = Default::default();
                let task = manager.submit("c1", "cli", &prompt, options).unwrap();
                task.id.as_str().to_owned()
            })
            .collect();
        let chat = chat_work_store(&db).unwrap();
        let chat_work: ChatWork = Rc::new(move || Ok(chat.clone()));
        let handler = CommandHandler::new(CommandHandlerDeps {
            task_manager: manager.clone(),
            channel: Rc::new(Stub {
                trace: trace.clone(),
                setup: json::parse("{}").unwrap(),
            }),
            provider_manager: None,
            dm_policy: None,
            user_profile_store: None,
            soul_loader: None,
            runtime_artifact_manager: None,
            project_scope_fingerprint: None,
            heartbeat_loop: None,
            chat_work,
            options: CommandHandlerOptions::default(),
        });
        let masked = |text: &str| {
            ids.iter().enumerate().fold(text.to_owned(), |t, (i, id)| {
                t.replace(id, &format!("${}", i + 1))
            })
        };
        let mut answers = Vec::new();
        for command in &commands {
            let command = command.as_array().unwrap();
            let name = command[0].as_str().unwrap().to_string_lossy();
            let args = strings(&command[1])
                .iter()
                .map(|a| match a.strip_prefix('$') {
                    Some(n) => JsString::from(ids[n.parse::<usize>().unwrap() - 1].as_str()),
                    None => JsString::from(a.as_str()),
                })
                .collect();
            let before = trace.events().len();
            handler
                .handle(
                    "c1".to_owned(),
                    TaskCommand::parse(&name).unwrap(),
                    args,
                    None,
                    Some("cli".to_owned()),
                )
                .await
                .unwrap();
            let said = trace.events()[before..]
                .iter()
                .filter_map(|event| {
                    let event = event.as_array()?;
                    let kind = event[0].as_str()?.to_string_lossy();
                    (kind == "text" || kind == "markdown").then(|| {
                        let text = event[2].as_str().unwrap().to_string_lossy();
                        Value::Array(vec![
                            event[0].clone(),
                            event[1].clone(),
                            Value::from(masked(&text).as_str()),
                        ])
                    })
                })
                .collect();
            answers.push(Value::Array(said));
        }
        let held: Vec<Value> = ids
            .iter()
            .map(|id| {
                let task = manager.get_status(id).unwrap().unwrap();
                Value::Array(vec![
                    Value::from(task.title.clone()),
                    Value::from(task.status.as_str()),
                ])
            })
            .collect();
        (answers, held)
    })
    .unwrap();

    let text = |v: &Value| json::stringify(v).unwrap();
    let recorded = |key: &str| wanted.get(key).unwrap().as_array().unwrap().to_vec();
    let (answers, held) = got;
    for (i, (got, wanted)) in answers.iter().zip(recorded("answers")).enumerate() {
        assert_eq!(text(got), text(&wanted), "command {i}");
    }
    assert_eq!(answers.len(), recorded("answers").len());
    assert_eq!(
        text(&Value::Array(held)),
        text(&Value::Array(recorded("held")))
    );
}
