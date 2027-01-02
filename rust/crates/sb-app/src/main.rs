//! `strada`: the ported commands run here, everything else is handed to Node.

use std::ffi::{OsStr, OsString};
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

#[cfg(unix)]
use sb_app::node_stdio::NodeStdio;
use sb_config::preset_cli::{self, Console};
use sb_door::Route;
use sb_log::runtime_paths;
use sb_values::cli::Widths;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if matches!(args.as_slice(), [only] if only == sb_app::native::VERSION_ARGUMENT) {
        say(
            &mut io::stdout(),
            &format!("{}\n", sb_app::native::built_version()),
        );
        return ExitCode::SUCCESS;
    }
    let root = install_root();
    if std::env::var_os("STRADA_ENGINE").is_some_and(|engine| engine == "rust") {
        return rust_engine(&root, &args);
    }
    match sb_door::route(&args, std::env::var_os("STRADA_ENGINE").as_deref()) {
        Route::Node => pass_through(&root, &args),
        Route::Preset(rest) => preset(&root, &args, rest),
    }
}

/// The root commands in this process.
fn rust_engine(root: &str, args: &[OsString]) -> ExitCode {
    // Windows' listing of running runtimes finds none by command line.
    #[cfg(unix)]
    name_as_the_app(root, args);
    ignore_file_size_signal();
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    ExitCode::from(sb_app::index::run(root, &args, widths()))
}

/// `status`, `kill` and `restart` of the Node engine find a runtime by its command line, which
/// names the app's script before `start`, `cli` or `supervise`
/// (`parsePsRuntimeProcesses`). A command that stays up is started once more, in place and under
/// the same pid, with that script in its first argument. Where that fails, it runs as it is and
/// the runtime lock still names it.
#[cfg(unix)]
fn name_as_the_app(root: &str, args: &[OsString]) {
    use std::os::unix::process::CommandExt;

    let stays = args
        .first()
        .is_some_and(|first| first == "start" || first == "cli" || first == "supervise");
    let script = sb_js::path::join(&[root, "dist", "index.js"]);
    let name = format!("strada {script}");
    if !stays
        || std::env::args_os()
            .next()
            .is_some_and(|first| *first == *name)
    {
        return;
    }
    if let Ok(program) = std::env::current_exe() {
        // Returns only when the program could not be started.
        let _ = std::process::Command::new(program)
            .arg0(name)
            .args(args)
            .exec();
    }
}

/// The install this program belongs to: the nearest folder above it, links resolved, whose
/// `package.json` names this package.
fn install_root() -> String {
    if let Some(root) = sb_app::native::handed_root() {
        return root;
    }
    let program = std::env::current_exe().and_then(sb_log::node_fs::canonicalize);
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
    let program = command.get_program().to_owned();
    let error = sb_door::exec(command);
    if sb_door::is_missing_node(&program, std::env::var_os("PATH").as_deref()) {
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

/// `process.stdout.columns` on Windows: libuv reports the width of the screen buffer.
#[cfg(windows)]
fn console_width(stream: windows_sys::Win32::System::Console::STD_HANDLE) -> Option<u16> {
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle,
    };
    // SAFETY: the call writes one structure of its own type and fails on a handle that is no
    // console's.
    #[allow(unsafe_code)]
    unsafe {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        (GetConsoleScreenBufferInfo(GetStdHandle(stream), &raw mut info) != 0)
            .then(|| u16::try_from(info.dwSize.X).ok())
            .flatten()
    }
}

fn widths() -> Widths {
    #[cfg(unix)]
    {
        Widths {
            stdout: columns(libc::STDOUT_FILENO).filter(|_| io::stdout().is_terminal()),
            stderr: columns(libc::STDERR_FILENO).filter(|_| io::stderr().is_terminal()),
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
        Widths {
            stdout: console_width(STD_OUTPUT_HANDLE).filter(|_| io::stdout().is_terminal()),
            stderr: console_width(STD_ERROR_HANDLE).filter(|_| io::stderr().is_terminal()),
        }
    }
}

/// Node ignores `SIGXFSZ`, so that a write over the file size limit fails with `EFBIG` and the
/// save lock is released. Only the ported commands do: an ignored signal would survive `exec`.
fn ignore_file_size_signal() {
    #[cfg(unix)]
    // SAFETY: sets the disposition of one signal to ignore; no handler runs.
    #[allow(unsafe_code)]
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
    }
}

/// The two output streams of a ported command.
#[cfg(unix)]
fn streams() -> (impl Write, impl Write) {
    use std::os::fd::AsFd;
    (
        NodeStdio::new(io::stdout().as_fd()),
        NodeStdio::new(io::stderr().as_fd()),
    )
}

#[cfg(not(unix))]
fn streams() -> (impl Write, impl Write) {
    (io::stdout(), io::stderr())
}

fn preset(root: &str, args: &[OsString], rest: &[OsString]) -> ExitCode {
    ignore_file_size_signal();
    let text = |a: &OsString| a.to_string_lossy().into_owned();
    let all: Vec<String> = args.iter().map(text).collect();
    let rest: Vec<String> = rest.iter().map(text).collect();
    let (mut out, mut err) = streams();
    let env = match sb_app::prepare_environment(runtime_paths::process_env(), root, &all) {
        Ok((_, env)) => env,
        Err(e) => {
            say(&mut err, &format!("Error: {e}\n"));
            return ExitCode::FAILURE;
        }
    };
    sb_app::environment::start_as_node();
    sb_app::environment::adopt(&env);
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
