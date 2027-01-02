//! `src/index.ts`, lines 806-862: the root launcher and its actions.

use sb_log::runtime_paths::Env;
use std::cell::{Cell, RefCell};
use std::io::IsTerminal;
use std::rc::Rc;

use sb_channels::channels::cli::repl::{Readline, ReadlineEvents, Terminal};
use sb_rt::{Task, start};

use super::{Cli, Leave};
use crate::core::launcher::{
    LauncherAction, LauncherMenuContext, Prompt, PromptError, RootLaunchOptions,
    get_launch_default_channel, prompt_launcher_action, resolve_quick_launch_action,
};
use crate::core::terminal_wizard::{SetupMethod, SystemTerminal};

type Question = Task<Result<String, PromptError>>;

/// `readline/promises` over the process's terminal, as the launcher's menu uses it.
pub struct LinePrompt {
    terminal: Rc<dyn Terminal>,
    rl: Rc<dyn Readline>,
    pending: Rc<RefCell<Option<Question>>>,
    closing: Rc<Cell<bool>>,
}

impl LinePrompt {
    /// `interactive` says whether input and output are terminals, where Ctrl+C and Ctrl+D close
    /// the interface and refuse the question; `ended` is what follows the end of any other input.
    pub fn new(terminal: Rc<dyn Terminal>, interactive: bool, ended: Rc<dyn Fn()>) -> Self {
        let pending: Rc<RefCell<Option<Question>>> = Rc::default();
        let closing = Rc::new(Cell::new(false));
        let (answering, asked, ours) = (pending.clone(), pending.clone(), closing.clone());
        let rl = terminal.create_interface(ReadlineEvents {
            // A line that no question waits for is dropped.
            line: Box::new(move |line| {
                if let Some(question) = answering.borrow_mut().take() {
                    question.settle(Ok(line));
                }
            }),
            close: Box::new(move || {
                if ours.get() {
                    return;
                }
                if interactive {
                    if let Some(question) = asked.borrow_mut().take() {
                        question.settle(Err(PromptError::Aborted));
                    }
                } else {
                    // The question is never answered, and nothing else keeps the process.
                    ended();
                }
            }),
        });
        Self {
            terminal,
            rl,
            pending,
            closing,
        }
    }
}

impl Prompt for LinePrompt {
    fn print(&self, line: &str) {
        self.terminal.log(line);
    }

    fn question(&self, prompt: &str) -> Question {
        let answer = Task::pending();
        *self.pending.borrow_mut() = Some(answer.clone());
        if !self.rl.question(prompt) {
            self.terminal.write(prompt);
        }
        answer
    }

    fn close(&self) {
        self.closing.set(true);
        self.rl.close();
    }
}

fn process_prompt(env: &Env) -> Rc<dyn Prompt> {
    Rc::new(LinePrompt::new(
        Rc::new(SystemTerminal::new(env)),
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
        Rc::new(|| std::process::exit(0)),
    ))
}

pub async fn run_root_launcher(cli: Rc<Cli>, options: RootLaunchOptions) -> Result<(), Leave> {
    let env = cli.env();
    let Ok(config) = sb_config::config::config::load_config(Some(&env)) else {
        cli.log("First-time setup is required before Strada can start.\n");
        let mode = if options.web {
            Some(SetupMethod::Web)
        } else if options.terminal {
            Some(SetupMethod::Terminal)
        } else {
            None
        };
        return start(super::start::run_setup_flow(cli, mode)).await;
    };

    if let Some(action) = resolve_quick_launch_action(options) {
        return start(run_launcher_action(cli, action)).await;
    }

    let default_channel = get_launch_default_channel(&cli.env()).map_err(Leave::thrown)?;

    if options.daemon == Some(true) {
        let action = LauncherAction::Start {
            channel_type: default_channel,
            daemon_mode: true,
        };
        return start(run_launcher_action(cli, action)).await;
    }

    let action = prompt_launcher_action(
        &LauncherMenuContext {
            default_channel,
            web_port: config.web.port,
            dashboard_port: config.dashboard.port,
        },
        process_prompt(&cli.env()),
    )
    .await
    .map_err(Leave::thrown)?;
    start(run_launcher_action(cli, action)).await
}

pub async fn run_launcher_action(cli: Rc<Cli>, action: LauncherAction) -> Result<(), Leave> {
    match action {
        LauncherAction::Start {
            channel_type,
            daemon_mode,
        } => {
            start(super::start::start_app(
                cli,
                channel_type,
                daemon_mode,
                None,
            ))
            .await
        }
        LauncherAction::Setup => start(super::start::run_setup_flow(cli, None)).await,
        LauncherAction::Doctor => start(super::modules::doctor(cli)).await,
        LauncherAction::Exit => Ok(()),
    }
}
