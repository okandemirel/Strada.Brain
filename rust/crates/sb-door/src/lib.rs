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

/// A running program cannot be replaced there: Node runs as a child of this one, which leaves
/// with its exit code. Ctrl+C and Ctrl+Break reach the whole console group, the child included,
/// so this process only outlives the child's shutdown. It returns only when the child could not
/// be started.
#[cfg(windows)]
pub fn exec(mut command: Command) -> io::Error {
    /// `SIGBREAK`, which `libc` does not name.
    const SIGBREAK: libc::c_int = 21;
    for signal in [libc::SIGINT, SIGBREAK] {
        // SAFETY: sets the disposition of one signal to ignore; no handler runs.
        #[allow(unsafe_code)]
        unsafe {
            libc::signal(signal, libc::SIG_IGN);
        }
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return error,
    };
    match child.wait() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => error,
    }
}

#[cfg(not(any(unix, windows)))]
pub fn exec(_command: Command) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "the Rust front door passes commands on only on Unix and Windows",
    )
}

/// Whether there is no Node to run, asked as the wrapper script asks it: `command -v`, which
/// wants an executable file and does not look inside. A file that is there and cannot be run,
/// for want of its interpreter, is not missing. `search` is `PATH`.
pub fn is_missing_node(node: &OsStr, search: Option<&OsStr>) -> bool {
    if node.as_encoded_bytes().contains(&b'/') {
        return !is_executable_file(Path::new(node));
    }
    !search.is_some_and(|search| {
        std::env::split_paths(search).any(|dir| is_executable_file(&dir.join(node)))
    })
}

#[cfg(unix)]
fn is_executable_file(file: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(name) = CString::new(file.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `name` is a C string that lives for the call.
    #[allow(unsafe_code)]
    let allowed = unsafe { libc::access(name.as_ptr(), libc::X_OK) } == 0;
    allowed && file.is_file()
}

#[cfg(not(unix))]
fn is_executable_file(file: &Path) -> bool {
    file.is_file()
}
