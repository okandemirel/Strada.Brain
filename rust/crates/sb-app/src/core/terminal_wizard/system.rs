//! What the wizard uses of the real process: the terminal and the programs it starts.

use std::io::IsTerminal;
use std::process::{Command, Stdio};
use std::rc::Rc;

use sb_channels::channels::cli::repl::{Readline, ReadlineEvents, Terminal};
use sb_channels::channels::cli::stdio::{StdTerminal, hold_input};
use sb_log::runtime_paths::Env;

/// The programs the wizard starts.
pub trait Commands {
    /// `spawnSync` with the terminal handed to the program. The exit code, if it left by one.
    fn run_inherited(
        &self,
        program: &str,
        args: &[&str],
        cwd: &str,
        env: &Env,
        shell: bool,
    ) -> Option<i32>;

    /// `spawn` of a detached program that is not waited for. `verbatim` hands Windows the
    /// arguments as they are. An error is a program that could not be started.
    fn spawn_detached(
        &self,
        program: &str,
        args: &[String],
        env: &Env,
        verbatim: bool,
    ) -> std::io::Result<()>;
}

pub struct SystemCommands;

impl Commands for SystemCommands {
    fn run_inherited(
        &self,
        program: &str,
        args: &[&str],
        cwd: &str,
        env: &Env,
        shell: bool,
    ) -> Option<i32> {
        let mut command = if shell {
            shell_command(program, args, env)
        } else {
            let mut command = Command::new(program);
            command.args(args);
            command
        };
        // Nothing of the terminal is read here while the program has it.
        let _input = hold_input();
        command
            .current_dir(cwd)
            .env_clear()
            .envs(env)
            .status()
            .ok()?
            .code()
    }

    fn spawn_detached(
        &self,
        program: &str,
        args: &[String],
        env: &Env,
        verbatim: bool,
    ) -> std::io::Result<()> {
        let mut command = Command::new(program);
        add_args(&mut command, args, verbatim);
        command
            .env_clear()
            .envs(env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        detach(&mut command);
        command.spawn().map(drop)
    }
}

/// The shell of `shell: true` on Windows. Names are case-insensitive there.
pub fn comspec(env: &Env) -> &str {
    env.iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("comspec"))
        .map_or("cmd.exe", |(_, value)| value.as_str())
}

/// What `spawnSync` with `shell: true` starts.
#[cfg(windows)]
fn shell_command(program: &str, args: &[&str], env: &Env) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new(comspec(env));
    command.raw_arg(format!("/d /s /c \"{program} {}\"", args.join(" ")));
    command
}

#[cfg(not(windows))]
fn shell_command(program: &str, args: &[&str], _env: &Env) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(format!("{program} {}", args.join(" ")));
    command
}

#[cfg(windows)]
fn add_args(command: &mut Command, args: &[String], verbatim: bool) {
    use std::os::windows::process::CommandExt;
    if verbatim {
        for arg in args {
            command.raw_arg(arg);
        }
    } else {
        command.args(args);
    }
}

#[cfg(not(windows))]
fn add_args(command: &mut Command, args: &[String], _verbatim: bool) {
    command.args(args);
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `setsid` is async-signal-safe and touches no memory.
    #[allow(unsafe_code)]
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

/// The process's terminal. Where it writes to a terminal, `readline` edits the line itself;
/// on Windows the console's own line editing is left to do that.
pub struct SystemTerminal {
    /// `TERM=dumb`.
    #[cfg(unix)]
    dumb: bool,
}

impl SystemTerminal {
    pub fn new(env: &Env) -> Self {
        #[cfg(not(unix))]
        let _ = env;
        Self {
            #[cfg(unix)]
            dumb: env.get("TERM").is_some_and(|term| term == "dumb"),
        }
    }
}

impl Terminal for SystemTerminal {
    fn log(&self, text: &str) {
        StdTerminal.log(text);
    }

    fn error(&self, text: &str) {
        StdTerminal.error(text);
    }

    fn write(&self, text: &str) {
        StdTerminal.write(text);
    }

    #[cfg(unix)]
    fn create_interface(&self, events: ReadlineEvents) -> Rc<dyn Readline> {
        if std::io::stdout().is_terminal() {
            super::line_terminal::open(events, self.dumb)
        } else {
            StdTerminal.create_interface(events)
        }
    }

    /// `readline` closes on Ctrl+C when it both reads from and writes to a terminal, so while
    /// the interface is open Ctrl+C closes it; otherwise it ends the process as usual.
    #[cfg(windows)]
    fn create_interface(&self, events: ReadlineEvents) -> Rc<dyn Readline> {
        let open = Rc::new(std::cell::Cell::new(true));
        let ReadlineEvents { line, close } = events;
        let closed = open.clone();
        let interface = StdTerminal.create_interface(ReadlineEvents {
            line,
            close: Box::new(move || {
                closed.set(false);
                close();
            }),
        });
        if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            close_on_interrupt(interface.clone(), open);
        }
        interface
    }
}

#[cfg(windows)]
fn close_on_interrupt(interface: Rc<dyn Readline>, open: Rc<std::cell::Cell<bool>>) {
    drop(sb_rt::start(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            if !open.get() {
                // `STATUS_CONTROL_C_EXIT`, what an unhandled Ctrl+C leaves.
                std::process::exit(0xC000_013A_u32.cast_signed());
            }
            interface.close();
        }
    }));
}
