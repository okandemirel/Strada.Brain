//! What a typed chat command needs before it may be dispatched (`instance-access.ts`).

use sb_contracts::tasks::types::TaskCommand;
use sb_js::{to_lower_case, trim};

use super::model::InstanceSurface;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandAuthorization {
    /// Needs nothing: a read, or the caller's own traffic scoped by the handler.
    Open,
    /// Only the instance owner may.
    OwnerOnly { surface: InstanceSurface },
    /// Acts on one named task: the caller must own that task.
    Task { task_id: String },
}

/// How a command's privilege depends on its arguments.
enum CommandRule {
    Never,
    Always(InstanceSurface),
    /// Privileged unless the first argument is one of these read subcommands.
    UnlessRead(InstanceSurface, &'static [&'static str]),
    /// Privileged only when the first argument is one of these write subcommands.
    WhenWrite(InstanceSurface, &'static [&'static str]),
    /// Acts on the task named at this argument, when there is one.
    NamesTask(usize),
    /// Acts on the task named at `at` when the first argument is one of `subs`.
    SubNamesTask {
        subs: &'static [&'static str],
        at: usize,
    },
}

/// `COMMAND_PRIVILEGE`: a new command does not compile until it is decided here.
fn command_rule(command: TaskCommand) -> CommandRule {
    use CommandRule::{Always, NamesTask, Never, SubNamesTask, UnlessRead, WhenWrite};
    use InstanceSurface::{InstanceControl, SetupWrite};
    use TaskCommand as C;
    match command {
        // Reads of this instance, and the caller's own lists.
        C::Tasks | C::Help | C::Agent | C::Measure | C::Guardian => Never,
        // These name a task, which the handler looks up across the whole process.
        C::Status | C::Detail | C::Cancel | C::Pause | C::Resume => NamesTask(0),
        C::Goal => SubNamesTask {
            subs: &["cancel"],
            at: 1,
        },
        // The caller's own run, resumed from its own checkpoint.
        C::Retry | C::Continue => Never,
        // Controlling the one shared daemon.
        C::Daemon => WhenWrite(InstanceControl, &["start", "stop", "restart"]),
        C::Autonomous => WhenWrite(InstanceControl, &["on", "off", "trust reset"]),
        C::Model => UnlessRead(InstanceControl, &["list", "listele", "info", "bilgi"]),
        C::Campaign => WhenWrite(
            InstanceControl,
            &[
                "revive", "resume", "devam", "continue", "waive", "muaf", "feragat",
            ],
        ),
        // Arbitrary shell in the shared project, as the daemon.
        C::Run => Always(InstanceControl),
        // Writing this instance's configuration.
        C::Routing => WhenWrite(SetupWrite, &["preset"]),
        C::Token => UnlessRead(SetupWrite, &[]),
        C::Persona => UnlessRead(SetupWrite, &["list", "listele"]),
        C::Vault => WhenWrite(SetupWrite, &["init", "sync"]),
    }
}

/// A task id an enforcement site can act on.
fn task_argument(args: &[String], at: usize) -> Option<String> {
    let raw = trim(args.get(at).map_or("", String::as_str));
    (!raw.is_empty()).then(|| raw.to_owned())
}

fn argument(args: &[String], at: usize) -> String {
    to_lower_case(trim(args.get(at).map_or("", String::as_str)))
}

/// What this command needs before it may run.
pub fn command_privilege(command: TaskCommand, args: &[String]) -> CommandAuthorization {
    use CommandAuthorization::{Open, OwnerOnly, Task};
    let sub = argument(args, 0);
    let task = |at| task_argument(args, at).map_or(Open, |task_id| Task { task_id });
    match command_rule(command) {
        CommandRule::Never => Open,
        CommandRule::Always(surface) => OwnerOnly { surface },
        // No argument at all is the "show me" form of every one of these.
        CommandRule::UnlessRead(surface, reads) => {
            if sub.is_empty() || reads.contains(&sub.as_str()) {
                Open
            } else {
                OwnerOnly { surface }
            }
        }
        // A write may be a subcommand and its argument ("trust reset").
        CommandRule::WhenWrite(surface, writes) => {
            let two = format!("{sub} {}", argument(args, 1));
            if writes.contains(&sub.as_str()) || writes.contains(&two.as_str()) {
                OwnerOnly { surface }
            } else {
                Open
            }
        }
        CommandRule::NamesTask(at) => task(at),
        CommandRule::SubNamesTask { subs, at } => {
            if subs.contains(&sub.as_str()) {
                task(at)
            } else {
                Open
            }
        }
    }
}
