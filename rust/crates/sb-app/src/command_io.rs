//! What a command writes and how it leaves: `console.log`, `console.error` and
//! `process.exitCode`, over the console of the preset command.

use sb_config::preset_cli::Console;
use sb_js::json::{self, Value};
use sb_values::cli::{Outcome, Stream};

pub struct Io<'a, 'c> {
    console: &'a mut Console<'c>,
    /// `process.exitCode`.
    pub exit_code: u8,
}

/// An action that threw, by its message: what `program.parseAsync().catch` is given.
pub type Thrown = String;

/// The values a command line gave.
#[derive(Debug)]
pub struct Invocation {
    /// The command names below `strada`, joined by spaces.
    pub command: String,
    pub arguments: Vec<String>,
    pub flags: Vec<&'static str>,
    pub values: Vec<(&'static str, String)>,
}

impl Invocation {
    pub fn flag(&self, long: &str) -> bool {
        self.flags.contains(&long)
    }

    pub fn value(&self, long: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(name, _)| *name == long)
            .map(|(_, value)| value.as_str())
    }

    pub fn argument(&self, at: usize) -> &str {
        self.arguments.get(at).map_or("", String::as_str)
    }
}

impl<'a, 'c> Io<'a, 'c> {
    pub fn new(console: &'a mut Console<'c>) -> Self {
        Io {
            console,
            exit_code: 0,
        }
    }

    pub fn log(&mut self, line: &str) {
        self.console.log(line);
    }

    pub fn error(&mut self, line: &str) {
        self.console.error(line);
    }

    /// `console.error(line); process.exitCode = 1`.
    pub fn fail(&mut self, line: &str) {
        self.error(line);
        self.exit_code = 1;
    }

    /// `process.stderr.write(text)`.
    pub fn write_err(&mut self, text: &str) {
        self.console.write(Stream::Stderr, text);
    }

    /// `console.log(JSON.stringify(value, null, 2))`.
    pub fn print_json(&mut self, value: &Value) -> Result<(), Thrown> {
        let text = json::stringify_pretty(value, "  ").map_err(|e| e.message)?;
        self.log(&text);
        Ok(())
    }

    /// Commander's own help and errors, which leave at once.
    pub fn parsed(&mut self, outcome: Outcome) -> Result<Invocation, u8> {
        match outcome {
            Outcome::Exit { stream, text, code } => {
                self.console.write(stream, &text);
                Err(code)
            }
            Outcome::Action {
                arguments,
                flags,
                values,
                path,
                ..
            } => Ok(Invocation {
                command: path.get(1..).unwrap_or_default().join(" "),
                arguments,
                flags,
                values,
            }),
        }
    }

    /// The end of an action, whatever it did.
    pub fn finish(mut self, ended: Result<(), Thrown>) -> u8 {
        if let Err(message) = ended {
            self.fail(&message);
        }
        self.console.finish(self.exit_code)
    }
}
