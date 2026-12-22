//! The front door (ARCHITECTURE 5.1): the command name and the root launch flags decide
//! between Rust and Node, and a command that is not ported is handed to the Node launcher in
//! this very process, so argv, standard streams, signals and the exit status are Node's own.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::process::Command;

/// The boolean options of the program itself, which may stand before a command name.
const ROOT_FLAGS: [&str; 8] = [
    "--daemon",
    "--web",
    "--terminal",
    "--cli",
    "--telegram",
    "--discord",
    "--slack",
    "--teams",
];

#[derive(Debug, PartialEq, Eq)]
pub enum Route<'a> {
    /// `preset`, with what follows the name.
    Preset(&'a [OsString]),
    /// Everything else, whatever it is.
    Node,
}

/// `engine` is `STRADA_ENGINE`: `node` sends every command back to Node.
pub fn route<'a>(args: &'a [OsString], engine: Option<&OsStr>) -> Route<'a> {
    if engine.is_some_and(|e| e == "node") {
        return Route::Node;
    }
    let mut rest = args.iter().enumerate();
    let command = rest.find(|(_, arg)| !ROOT_FLAGS.iter().any(|flag| *arg == flag));
    match command {
        Some((at, name)) if name == "preset" => {
            Route::Preset(args.get(at + 1..).unwrap_or_default())
        }
        _ => Route::Node,
    }
}

/// What the `strada` wrapper script runs: the launcher of the install at `root`, on the Node
/// that `STRADA_NODE_PATH` names, else the one on `PATH`.
pub fn node_command(root: &Path, node_path: Option<&OsStr>, args: &[OsString]) -> Command {
    let node = node_path
        .filter(|p| !p.is_empty())
        .unwrap_or(OsStr::new("node"));
    let mut command = Command::new(node);
    command
        .arg(root.join("scripts").join("source-launcher.mjs"))
        .args(["--wrapper-kind", "posix", "--wrapper-path"])
        .arg(root.join("strada"))
        .args(args);
    command
}

/// The wrapper script's words when there is no Node to run; it writes them to standard output.
pub const NO_NODE: &str =
    "Strada requires Node.js 20+.\nInstall Node.js, then run ./strada again.\n";

/// Replaces this process with `command`. It returns only when that could not be done.
#[cfg(unix)]
pub fn exec(mut command: Command) -> io::Error {
    use std::os::unix::process::CommandExt;
    command.exec()
}

/// Windows needs a child in a job object (5.1), which is not built yet.
#[cfg(not(unix))]
pub fn exec(_command: Command) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "the Rust front door passes commands on only on Unix so far",
    )
}

/// Whether an [`exec`] failure means there is no Node to run, as `command -v` would say.
pub fn is_missing_node(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    )
}
