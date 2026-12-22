//! `strada`: the ported commands run here, everything else is handed to Node.

use std::ffi::{OsStr, OsString};
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use sb_config::preset_cli::{self, Console};
use sb_door::Route;
use sb_log::runtime_paths;
use sb_values::cli::Widths;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let root = install_root();
    match sb_door::route(&args, std::env::var_os("STRADA_ENGINE").as_deref()) {
        Route::Node => pass_through(&root, &args),
        Route::Preset(rest) => preset(&root, &args, rest),
    }
}

/// The install this program belongs to: the nearest folder above it, links resolved, whose
/// `package.json` names this package.
fn install_root() -> String {
    let program = std::env::current_exe().and_then(std::fs::canonicalize);
    let folder = program
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_string_lossy().into_owned()))
        .unwrap_or_else(|| ".".to_owned());
    runtime_paths::resolve_install_root(&folder)
}

/// A line to a stream that may take nothing, which there is nobody to tell about.
fn say(stream: &mut dyn Write, text: &str) {
    let _ = stream
        .write_all(text.as_bytes())
        .and_then(|()| stream.flush());
}

fn pass_through(root: &str, args: &[OsString]) -> ExitCode {
    let node = std::env::var_os("STRADA_NODE_PATH");
    let command = sb_door::node_command(root.as_ref(), node.as_deref().map(OsStr::new), args);
    let error = sb_door::exec(command);
    if sb_door::is_missing_node(&error) {
        say(&mut io::stdout(), sb_door::NO_NODE);
    } else {
        say(
            &mut io::stderr(),
            &format!("Could not start Strada: {error}\n"),
        );
    }
    ExitCode::FAILURE
}

/// `process.stdout.columns`.
#[cfg(unix)]
fn columns(fd: libc::c_int) -> Option<u16> {
    let mut size = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: TIOCGWINSZ writes one `winsize`, which `size` is, and fails on anything that is
    // no terminal.
    #[allow(unsafe_code)]
    let failed = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &raw mut size) } != 0;
    (!failed).then_some(size.ws_col)
}

fn widths() -> Widths {
    #[cfg(unix)]
    {
        Widths {
            stdout: columns(libc::STDOUT_FILENO).filter(|_| io::stdout().is_terminal()),
            stderr: columns(libc::STDERR_FILENO).filter(|_| io::stderr().is_terminal()),
        }
    }
    #[cfg(not(unix))]
    {
        Widths::default()
    }
}

fn preset(root: &str, args: &[OsString], rest: &[OsString]) -> ExitCode {
    let text = |a: &OsString| a.to_string_lossy().into_owned();
    let all: Vec<String> = args.iter().map(text).collect();
    let rest: Vec<String> = rest.iter().map(text).collect();
    let (mut out, mut err) = (io::stdout(), io::stderr());
    if let Err(e) = sb_app::prepare(runtime_paths::process_env(), root, &all) {
        say(&mut err, &format!("Error: {e}\n"));
        return ExitCode::FAILURE;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(e) => {
            say(&mut err, &format!("Error: {e}\n"));
            return ExitCode::FAILURE;
        }
    };
    let widths = widths();
    let mut console = Console::new(&mut out, &mut err);
    let code = runtime.block_on(preset_cli::run(&rest, ".env", widths, &mut console));
    ExitCode::from(code)
}
