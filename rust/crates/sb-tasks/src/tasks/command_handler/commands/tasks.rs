//! `/status`, `/cancel`, `/tasks`, `/detail`, `/goal`, `/run`, `/pause`, `/resume`, `/daemon`,
//! `/agent` and `/help`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::{
    ACTIVE_STATUSES, GOAL_RUN_CHANNEL, Task, TaskCancelReason, TaskStatus,
};
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, round};
use sb_js::{JsString, trim_units};
use sb_tools::agents::tools::shell_exec::ShellExecTool;
use sb_turn::agents::orchestrator_write_gate::{
    ChatWork, ConfirmationWait, WriteConfirmationOutcome, note_waiting_person,
    request_write_confirmation,
};

use super::super::format::{
    cat, format_task_brief, format_task_detail, format_task_status, join, units,
};
use super::dispatch::{CommandHandler, joined, lossy, lower, said};
use crate::js::awaited;

/// `noteWaitingPerson(task, asker)`: a campaign's and a daemon's tasks never have one.
fn note_person(
    chat_work: &ChatWork,
    task: Option<&Task>,
    asker: &ChatCaller,
) -> Result<(), AppError> {
    let Some(task) = task else {
        return Ok(());
    };
    note_waiting_person(
        chat_work,
        &task.id,
        task.origin.map(|origin| origin.as_str()),
        task.campaign_id.as_deref(),
        asker.user_id.as_deref(),
    )
}

fn task_list(heading: &str, tasks: &[Task]) -> JsString {
    let lines: Vec<JsString> = tasks.iter().map(format_task_brief).collect();
    cat(&[&units(heading), join(&lines, "\n").units()])
}

/// `/help`; `{hours}` is the default of `/autonomous on`.
const HELP: &str = "\
*Task Commands*\n\
\n\
`/status [id]` - Show active task status\n\
`/cancel [id]` - Cancel a running task\n\
`/tasks` - List recent tasks\n\
`/detail <id>` - Show full task details\n\
`/help` - Show this help\n\
\n\
*Build Commands*\n\
\n\
`/campaign` (`/kampanya`) - Measured campaign status: milestones, attempts, time box, current task, guardian\n\
`/campaign revive` - Continue a failed/refused campaign (same as `kampanya devam`)\n\
`/campaign rows [milestone]` (`satırlar`) - The GDD rows each milestone is judged on, with their tests and last results\n\
`/campaign waive <row|§section> <reason>` (`muaf`) - Take GDD rows out of judgement; the campaign owner only, disclosed in the report\n\
`/campaign rejudge [campaign id]` (`yargıla`) - Replay the scope judge on every settled milestone; changes nothing\n\
`/campaign measure` or `/measure` (`/ölç`) - Run the delivery-gate measurement now: scenes, renderers, placeholder sprites, unbound art\n\
`/guardian` (`/bekçi`) - Real-tree guardian: last compile verdict, fix task, escalation\n\
\n\
*Goal Commands*\n\
\n\
`/goal <description>` - Start a goal\n\
`/goal list` - List goals\n\
`/goal cancel [id]` - Cancel a goal\n\
\n\
*Model Commands*\n\
\n\
`/model` - Show Strada's current provider routing policy\n\
`/model list` - List available worker providers\n\
`/model <provider>` - Bias routing toward a provider\n\
`/model <provider>/<model>` - Bias routing toward a provider/model\n\
`/model pin <provider>[/model]` - Hard-pin all phases to one provider/model\n\
`/model unpin` - Remove a hard pin and keep the same provider/model as a bias\n\
`/model info [provider]` - Show provider capabilities\n\
`/model reset` - Return to Strada's system default routing bias\n\
\n\
*Autonomous Mode*\n\
\n\
`/autonomous on [hours]` - Enable autonomous mode (default: {hours}h, max: 168h)\n\
`/autonomous off` - Disable autonomous mode\n\
`/autonomous` - Show autonomous mode status\n\
`/autonomous trust [reset]` - Show or clear what your yes answers now approve\n\
\n\
*Personality*\n\
\n\
`/persona` - Show active personality profile\n\
`/persona list` - List all profiles\n\
`/persona switch <name>` - Switch to a profile\n\
`/persona create <name>` - Create a custom profile\n\
`/persona delete <name>` - Delete a custom profile\n\
\n\
*Daemon Mode*\n\
\n\
`/daemon` - Show daemon status\n\
`/daemon start` - Start daemon heartbeat loop (requires startup with --daemon)\n\
`/daemon stop` - Stop daemon heartbeat loop\n\
`/daemon triggers` - Show active triggers\n\
\n\
*Agent Core*\n\
\n\
`/agent` - Show agent core status\n\
\n\
*Routing*\n\
\n\
`/routing` - Show routing status\n\
`/routing preset <name>` - Switch routing preset (budget/balanced/performance)\n\
`/routing info` - Show recent routing decisions\n\
\n\
*Recovery*\n\
\n\
`/token <value>` - Set interactive token budget (e.g. /token 500k). Alias: /budget\n\
`/retry` - Replay the most recent pending checkpoint (budget_exceeded / provider_failed)\n\
`/continue` - Session-level resume from the latest checkpoint (alias of /retry)\n\
\n\
*Vault*\n\
\n\
`/vault status [id]` - Show registered vault health\n\
`/vault init <path|id>` - Register and initialize a project path, or initialize an existing vault id\n\
`/vault sync [id]` - Reindex all vaults, or one vault id\n\
\n\
*Shell*\n\
\n\
`/run <command>` - Run a shell command in the project (asks for confirmation first)\n\
\n\
Turkish: /durum, /iptal, /gorevler, /detay, /yardim, /hedef, /kisilik, /ajan, /yonlendirme, /model listele, /model bilgi, /model sıfırla, /butce, /dene, /surdur, /calistir\n\
\n\
Send any other message to start a new background task.";

impl CommandHandler {
    /// The first of the chat's tasks in one of `wanted` states that the caller may act on.
    fn first_own_task(
        &self,
        caller: &ChatCaller,
        wanted: impl Fn(TaskStatus) -> bool,
    ) -> Result<Option<Task>, AppError> {
        for task in self.task_manager.list_tasks(&caller.chat_id, None)? {
            if wanted(task.status) && self.may_act_on_task(&task, caller, true)? {
                return Ok(Some(task));
            }
        }
        Ok(None)
    }

    pub(super) async fn handle_status(
        &self,
        caller: &ChatCaller,
        task_id: Option<&JsString>,
    ) -> Result<(), AppError> {
        let chat_id = caller.chat_id.as_str();
        if let Some(task_id) = task_id {
            let Some(task) = self.caller_task(&task_id.to_string_lossy(), caller)? else {
                return self
                    .say_about(chat_id, "Task ", task_id, " not found.")
                    .await;
            };
            return self.markdown_js(chat_id, &format_task_status(&task)).await;
        }

        // All active tasks of this chat
        let mut active = self.task_manager.list_tasks(chat_id, None)?;
        active.retain(|t| ACTIVE_STATUSES.contains(&t.status));
        if active.is_empty() {
            if let Some(line) = self.campaign_one_liner(chat_id)? {
                let text = format!("No active tasks.\n{line}");
                return self.markdown(chat_id, &text).await;
            }
            return self.say(chat_id, "No active tasks.").await;
        }

        self.markdown_js(chat_id, &task_list("*Active Tasks*\n\n", &active))
            .await
    }

    pub(super) async fn handle_cancel(
        &self,
        caller: &ChatCaller,
        task_id: Option<&JsString>,
    ) -> Result<(), AppError> {
        let chat_id = caller.chat_id.as_str();
        let task_id = match task_id {
            None => {
                // The caller's most recent active task.
                let Some(active) = self.first_own_task(caller, |s| ACTIVE_STATUSES.contains(&s))?
                else {
                    return self.say(chat_id, "No active tasks to cancel.").await;
                };
                active.id
            }
            Some(task_id) => {
                if self
                    .caller_task(&task_id.to_string_lossy(), caller)?
                    .is_none()
                {
                    return self
                        .say_about(chat_id, "Task ", task_id, " not found.")
                        .await;
                }
                task_id.to_string_lossy()
            }
        };

        // A person typed this.
        let text = if self.task_manager.cancel(&task_id, TaskCancelReason::User)? {
            format!("Task {task_id} cancelled.")
        } else {
            format!("Could not cancel task {task_id}. It may already be finished.")
        };
        self.say(chat_id, &text).await
    }

    pub(super) async fn handle_tasks(&self, chat_id: &str) -> Result<(), AppError> {
        let tasks = self.task_manager.list_tasks(chat_id, None)?;
        if tasks.is_empty() {
            return self.say(chat_id, "No tasks found.").await;
        }
        self.markdown_js(chat_id, &task_list("*Recent Tasks*\n\n", &tasks))
            .await
    }

    pub(super) async fn handle_detail(
        &self,
        caller: &ChatCaller,
        task_id: Option<&JsString>,
    ) -> Result<(), AppError> {
        let chat_id = caller.chat_id.as_str();
        let Some(task_id) = task_id else {
            return self.say(chat_id, "Usage: /detail <task_id>").await;
        };
        let Some(task) = self.caller_task(&task_id.to_string_lossy(), caller)? else {
            return self
                .say_about(chat_id, "Task ", task_id, " not found.")
                .await;
        };
        self.markdown_js(chat_id, &format_task_detail(&task)?).await
    }

    pub(super) async fn handle_goal(
        &self,
        caller: &ChatCaller,
        words: &[JsString],
    ) -> Result<(), AppError> {
        let chat_id = caller.chat_id.as_str();
        let args = &lossy(words);
        let Some(subcommand) = lower(args, 0) else {
            return self
                .say(
                    chat_id,
                    "Usage: /goal <description> | /goal list | /goal cancel [id]",
                )
                .await;
        };

        if subcommand == "list" {
            return awaited(self.handle_tasks(chat_id)).await;
        }
        if subcommand == "cancel" {
            return awaited(self.handle_cancel(caller, said(words, 1))).await;
        }

        // Default: submit as a goal task
        let prompt = joined(words, 0).slice(0, Some(2000));
        let user = super::super::access::identity_key(chat_id, caller.user_id.as_deref());
        let task = self
            .task_manager
            .submit(chat_id, GOAL_RUN_CHANNEL, &prompt, &user)?;
        note_person(&self.chat_work, Some(&task), caller)?;
        let reply = cat(&[
            &units("Goal submitted: "),
            prompt.slice(0, Some(80)).units(),
        ]);
        self.say_js(chat_id, &reply).await
    }

    pub(super) async fn handle_help(&self, chat_id: &str) -> Result<(), AppError> {
        let help = HELP.replace("{hours}", &number_to_string(self.autonomous_default_hours));
        self.markdown(chat_id, &help).await
    }

    /// `/run <command>`: a shell command from chat, always behind a confirmation, whatever the
    /// autonomous mode.
    pub(super) async fn handle_run(
        &self,
        chat_id: &str,
        words: &[JsString],
        user_id: Option<&str>,
    ) -> Result<(), AppError> {
        let typed = joined(words, 0);
        let command = JsString::from_units(trim_units(typed.units()).to_vec());
        if command.is_empty() {
            return self
                .say(chat_id, "Usage: /run <command> (e.g. /run dotnet build)")
                .await;
        }
        let project_path = self.wired(|w| w.project_path.clone());
        let Some(project_path) = project_path.filter(|p| !p.is_empty()) else {
            return self
                .say(
                    chat_id,
                    "Shell execution is not available: no project path is configured in this runtime.",
                )
                .await;
        };

        let mut input = Object::new();
        input.insert("command", Value::String(command.clone()));
        // Unconditional confirmation; a channel that cannot ask declines.
        let confirmed = awaited(request_write_confirmation(
            self.channel.clone(),
            chat_id,
            user_id,
            "shell_exec",
            &Value::Object(input.clone()),
            None,
            ConfirmationWait {
                signal: None,
                why: None,
            },
        ))
        .await?;
        if confirmed != WriteConfirmationOutcome::Approved {
            let shown = command.slice(0, Some(100));
            let text = cat(&[&units("Command cancelled: `"), shown.units(), &units("`")]);
            return self.say_js(chat_id, &text).await;
        }

        let tool = Rc::new(ShellExecTool::new());
        let context = ToolContext {
            project_path: project_path.clone(),
            working_directory: project_path,
            read_only: false,
            ..ToolContext::default()
        };
        // The `try` takes in the send of the result too.
        let shown = match self.run_shell(&tool, input, context).await {
            Ok((is_error, content)) => {
                let heading = if is_error {
                    "*Command failed*"
                } else {
                    "*Command output*"
                };
                let text = cat(&[
                    &units(&format!("{heading}\n\n```\n")),
                    content.units(),
                    &units("\n```"),
                ]);
                self.markdown_js(chat_id, &text).await
            }
            Err(error) => Err(error),
        };
        match shown {
            Ok(()) => Ok(()),
            Err(error) => {
                let text = format!("*Command failed*\n\n{}", error.message);
                self.markdown(chat_id, &text).await
            }
        }
    }

    async fn run_shell(
        &self,
        tool: &Rc<ShellExecTool>,
        input: Object,
        context: ToolContext,
    ) -> Result<(bool, JsString), AppError> {
        use sb_contracts::agents::tools::tool_core_interface::IToolBase;
        let result = awaited(tool.execute(input, context)).await?;
        Ok((result.is_error == Some(true), result.content))
    }

    pub(super) async fn handle_pause(
        &self,
        caller: &ChatCaller,
        task_id: Option<&JsString>,
    ) -> Result<(), AppError> {
        let chat_id = caller.chat_id.as_str();
        let task_id = match task_id {
            None => {
                let Some(running) = self.first_own_task(caller, |s| s == TaskStatus::Executing)?
                else {
                    return self.say(chat_id, "No running tasks to pause.").await;
                };
                running.id
            }
            Some(task_id) => {
                if self
                    .caller_task(&task_id.to_string_lossy(), caller)?
                    .is_none()
                {
                    return self
                        .say_about(chat_id, "Task ", task_id, " not found.")
                        .await;
                }
                task_id.to_string_lossy()
            }
        };

        if !self.task_manager.pause_task(&task_id)? {
            let text = format!("Could not pause task {task_id}. It may not be running.");
            return self.say(chat_id, &text).await;
        }
        let text = format!("Task {task_id} paused. Resuming automatically...");
        self.say(chat_id, &text).await?;
        let tasks = self.task_manager.clone();
        let chat_work = self.chat_work.clone();
        let caller = caller.clone();
        sb_rt::set_timeout(500.0, move || {
            let resumed = tasks
                .resume_task(&task_id)
                .and_then(|task| note_person(&chat_work, task.as_ref(), &caller));
            if let Err(error) = resumed {
                sb_rt::uncaught(sb_rt::Thrown(crate::error_text(&error)));
            }
        });
        Ok(())
    }

    pub(super) async fn handle_resume(
        &self,
        caller: &ChatCaller,
        task_id: Option<&JsString>,
    ) -> Result<(), AppError> {
        let chat_id = caller.chat_id.as_str();
        let task_id = match task_id {
            None => {
                let Some(paused) = self.first_own_task(caller, |s| s == TaskStatus::Paused)? else {
                    return self.say(chat_id, "No paused tasks to resume.").await;
                };
                paused.id
            }
            Some(task_id) => {
                if self
                    .caller_task(&task_id.to_string_lossy(), caller)?
                    .is_none()
                {
                    let before = "Could not resume task ";
                    return self
                        .say_about(chat_id, before, task_id, ": no such task.")
                        .await;
                }
                task_id.to_string_lossy()
            }
        };

        let result = self.task_manager.resume_task(&task_id)?;
        note_person(&self.chat_work, result.as_ref(), caller)?;
        if result.is_some() {
            return self.say(chat_id, &format!("Task {task_id} resumed.")).await;
        }
        // Say what the task is, not what it "may" be.
        let text = match self.task_manager.task_status(&task_id)? {
            None => format!("Could not resume task {task_id}: no such task."),
            Some(task) if task.status == TaskStatus::Paused => format!(
                "Task {task_id} is paused but could not be resumed: a newer task in its lineage is still running or already completed."
            ),
            // Retired on this very call: its lineage already continues under a newer task.
            Some(task) if task.cancel_reason == Some(TaskCancelReason::Superseded) => format!(
                "Task {task_id} was already continued by a newer task in its lineage; nothing to resume."
            ),
            Some(task) => {
                let hint = match task.status {
                    TaskStatus::Blocked | TaskStatus::Failed => " Use /retry to run it again.",
                    _ => "",
                };
                format!(
                    "Task {task_id} is {}, not paused.{hint}",
                    task.status.as_str()
                )
            }
        };
        self.say(chat_id, &text).await
    }

    pub(super) async fn handle_daemon(
        &self,
        caller: &ChatCaller,
        args: &[String],
    ) -> Result<(), AppError> {
        let chat_id = caller.chat_id.as_str();
        let subcommand = lower(args, 0).unwrap_or_default();
        let heartbeat = self.wired(|w| w.heartbeat_loop.clone());
        const START_FLAG: &str = "Daemon mode is not available. Start with --daemon flag.";

        // status / no args → show the current state
        if subcommand.is_empty() || subcommand == "status" {
            let Some(heartbeat) = heartbeat else {
                return self.say(chat_id, START_FLAG).await;
            };
            let running = heartbeat.is_running();
            let status = heartbeat.get_daemon_status()?;
            let interval = if status.interval_ms != 0.0 && !status.interval_ms.is_nan() {
                format!(
                    "Interval: {}s",
                    number_to_string(round(status.interval_ms / 1000.0))
                )
            } else {
                String::new()
            };
            let text = format!(
                "*Daemon Status*\n\nStatus: {}\nTriggers: {}\n{interval}",
                if running { "Running" } else { "Stopped" },
                number_to_string(status.trigger_count),
            );
            return self.markdown(chat_id, &text).await;
        }

        if subcommand == "start" {
            let Some(heartbeat) = heartbeat else {
                return self.say(chat_id, START_FLAG).await;
            };
            if heartbeat.is_running() {
                return self.say(chat_id, "Daemon is already running.").await;
            }
            heartbeat.start()?;
            return self.say(chat_id, "Daemon started.").await;
        }

        if subcommand == "stop" {
            let Some(heartbeat) = heartbeat else {
                return self.say(chat_id, "Daemon mode is not available.").await;
            };
            if !heartbeat.is_running() {
                return self.say(chat_id, "Daemon is already stopped.").await;
            }
            heartbeat.stop()?;
            return self.say(chat_id, "Daemon stopped.").await;
        }

        if subcommand == "triggers" {
            let Some(heartbeat) = heartbeat else {
                return self.say(chat_id, "Daemon mode is not available.").await;
            };
            // The trigger list is exposed through the daemon status
            let status = heartbeat.get_daemon_status()?;
            if !status.running {
                return self
                    .say(chat_id, "Daemon is not running. No active triggers.")
                    .await;
            }
            let text = format!(
                "*Daemon Triggers*\n\n{} trigger(s) registered.\nUse the dashboard for detailed trigger info.",
                number_to_string(status.trigger_count),
            );
            return self.markdown(chat_id, &text).await;
        }

        self.say(
            chat_id,
            "Usage: /daemon | /daemon start | /daemon stop | /daemon triggers (daemon-capable startup required)",
        )
        .await
    }

    // ── W8-11, owner list: the fixed paragraph of /agent ─────────────────────
    pub(super) async fn handle_agent(
        &self,
        chat_id: &str,
        args: &[String],
    ) -> Result<(), AppError> {
        let subcommand = lower(args, 0).unwrap_or_default();
        if subcommand.is_empty() || subcommand == "status" {
            return self
                .markdown(
                    chat_id,
                    "*Agent Core Status*\n\n\
                     Agent Core is the autonomous reasoning engine that observes the environment, \
                     reasons about what to do, and acts proactively.\n\n\
                     The agent activates when daemon mode is running with `/autonomous on`.\n\n\
                     Use `/daemon` to check daemon status.\n\
                     Use `/autonomous` to check autonomous mode status.",
                )
                .await;
        }
        self.say(chat_id, "Usage: /agent").await
    }
    // ── end of W8-11 ─────────────────────────────────────────────────────────
}
