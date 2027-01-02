//! The `readline/promises` interface the wizard asks with.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_channels::channels::cli::repl::{Readline, ReadlineEvents, Terminal};
use sb_rt::Task;

use super::TerminalWizardDeps;

pub(super) struct Prompter {
    terminal: Rc<dyn Terminal>,
    rl: Rc<dyn Readline>,
    pending: Rc<RefCell<Option<Task<String>>>>,
    /// The wizard closed it; otherwise the person did, which cancels the setup.
    intentional: Rc<Cell<bool>>,
}

impl Prompter {
    pub(super) fn new(deps: &TerminalWizardDeps) -> Self {
        let pending: Rc<RefCell<Option<Task<String>>>> = Rc::default();
        let intentional = Rc::new(Cell::new(false));
        let (answering, closing) = (pending.clone(), intentional.clone());
        let (console, exit) = (deps.terminal.clone(), deps.exit.clone());
        let rl = deps.terminal.create_interface(ReadlineEvents {
            // A line that no question waits for is dropped.
            line: Box::new(move |line| {
                let question = answering.borrow_mut().take();
                if let Some(question) = question {
                    question.settle(line);
                }
            }),
            close: Box::new(move || {
                if !closing.get() {
                    console.log("\n\nSetup cancelled.");
                    exit(0);
                }
            }),
        });
        Self {
            terminal: deps.terminal.clone(),
            rl,
            pending,
            intentional,
        }
    }

    /// `rl.question`. An interface that closes leaves it unanswered.
    pub(super) async fn question(&self, prompt: &str) -> String {
        let answer = Task::pending();
        *self.pending.borrow_mut() = Some(answer.clone());
        if !self.rl.question(prompt) {
            self.terminal.write(prompt);
        }
        answer.await
    }

    /// `intentionalClose = true; rl.close()`.
    pub(super) fn close(&self) {
        self.intentional.set(true);
        self.rl.close();
    }
}
