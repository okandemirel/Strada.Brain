//! The two cases of `tasks/command-handler.test.ts` over the real profile store and policy.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod command_world;

use std::rc::Rc;

use command_world::Trace;
use command_world::services::{Stub, Tasks};
use sb_contracts::AppError;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::CommandGate;
use sb_js::json::Value;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_tasks::tasks::command_handler::{CommandHandler, CommandHandlerDeps, CommandHandlerOptions};
use sb_turn::agents::orchestrator_write_gate::ChatWork;

struct World {
    handler: Rc<CommandHandler>,
    policy: Rc<DMPolicy>,
    profiles: Rc<UserProfileStore>,
    trace: Trace,
}

impl World {
    fn new(default_hours: f64, log: &str) -> Self {
        let db = Db::spawn().unwrap();
        let profile_db = db.open(":memory:").unwrap();
        let profiles = Rc::new(UserProfileStore::new(db.clone(), profile_db).unwrap());
        let policy = Rc::new(DMPolicy::new());
        let trace = Trace::new(log);
        let empty = Value::Object(sb_js::json::Object::new());
        let chat_work: ChatWork =
            Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())));
        let handler = CommandHandler::new(CommandHandlerDeps {
            task_manager: Rc::new(Tasks::new(trace.clone(), &empty, 0.0)),
            channel: Rc::new(Stub {
                trace: trace.clone(),
                setup: empty,
            }),
            provider_manager: None,
            dm_policy: Some(policy.clone()),
            user_profile_store: Some(profiles.clone()),
            soul_loader: None,
            runtime_artifact_manager: None,
            project_scope_fingerprint: None,
            heartbeat_loop: None,
            chat_work,
            options: CommandHandlerOptions {
                autonomous_default_enabled: Some(true),
                autonomous_default_hours: Some(default_hours),
                instance_authority: None,
            },
        });
        Self {
            handler,
            policy,
            profiles,
            trace,
        }
    }

    async fn autonomous(&self, args: &[&str]) -> Vec<String> {
        let before = self.trace.events().len();
        let args = args.iter().map(|a| (*a).to_owned()).collect();
        self.handler
            .handle(
                "chat-1".to_owned(),
                TaskCommand::Autonomous,
                args,
                Some("user-42".to_owned()),
                None,
            )
            .await
            .unwrap();
        self.trace.events()[before..]
            .iter()
            .filter_map(|e| {
                let e = e.as_array()?;
                (e[0].as_str()?.to_string_lossy() == "text")
                    .then(|| e[2].as_str().unwrap().to_string_lossy())
            })
            .collect()
    }
}

fn played(default_hours: f64, case: impl AsyncFnOnce(World) + 'static) {
    let dir = sb_replay::TempDir::new().unwrap();
    let log = dir.join("log");
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
    sb_rt::run(async move { case(World::new(default_hours, &log)).await }).unwrap();
}

#[test]
fn autonomous_uses_the_configured_default_hours_when_none_are_provided() {
    played(36.0, async |world| {
        let before = sb_rt::date_now();
        let said = world.autonomous(&["on"]).await;
        let state = world.profiles.is_autonomous_mode("user-42").await.unwrap();
        assert!(state.enabled);
        let expires = state.expires_at.unwrap();
        assert!(expires >= before + 35.0 * 3_600_000.0);
        assert!(expires <= before + 36.0 * 3_600_000.0 + 5_000.0);
        assert_eq!(
            said,
            [
                "Autonomous mode enabled for 36 hours. I'll execute tasks without asking for approval."
            ]
        );
    });
}

#[test]
fn autonomous_hydrates_status_from_the_configured_defaults_without_overriding_explicit_off() {
    played(12.0, async |world| {
        let said = world.autonomous(&[]).await;
        assert!(world.policy.is_autonomous_active("chat-1", Some("user-42")));
        assert!(
            said.iter()
                .any(|s| s.contains("Autonomous mode is enabled."))
        );

        world
            .profiles
            .set_autonomous_mode("user-42", false, None)
            .await
            .unwrap();
        let said = world.autonomous(&[]).await;
        assert_eq!(said, ["Autonomous mode is currently disabled."]);
    });
}
