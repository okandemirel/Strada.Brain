//! The wrapper scripts `strada`, `strada.js` and `strada.cmd`: find a Node, then run the
//! launcher. The launcher is run here, in this process, with that Node for the app.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use sb_js::path::win32;
use sb_log::runtime_paths::Env;
use sb_proc::host::{win32_dirname, win32_join};

use crate::scripts::source_launcher::bindings::windows::CMD_NODE_DOWNLOAD_POWERSHELL;
use crate::scripts::source_launcher::{self as launcher, Launcher};

/// `strada`: with no Node, its two lines on standard output; else the launcher of the folder
/// the script stands in. `script` is `$0`, `args` are the script's.
pub fn strada(script: &str, args: &[String]) -> i32 {
    let env = launcher::Launcher::from_process(String::new(), String::new()).env;
    let node = env
        .get("STRADA_NODE_PATH")
        .filter(|v| !v.is_empty())
        .map_or("node", String::as_str)
        .to_owned();
    let search = env.get("PATH").map(OsString::from);
    if sb_door::is_missing_node(node.as_ref(), search.as_deref()) {
        print!("{}", sb_door::NO_NODE);
        return 1;
    }
    let root = script_folder(script, env.get("PWD").map(String::as_str));
    let launcher = Launcher::from_process(root.clone(), exec_path(&node, search.as_ref()));
    let mut argv = vec![
        "--wrapper-kind".to_owned(),
        "posix".to_owned(),
        "--wrapper-path".to_owned(),
        format!("{root}/strada"),
    ];
    argv.extend_from_slice(args);
    launcher::main(&launcher, &argv)
}

/// `strada.js`: `main()` of the launcher beside it, run by the Node at `exec_path`.
pub fn strada_js(script: &str, exec_path: &str, args: &[String]) -> i32 {
    let root = script_folder(script, None);
    let launcher = Launcher::from_process(root, exec_path.to_owned());
    launcher::main(&launcher, args)
}

/// `cd -- "$(dirname -- "$0")" && pwd`: the folder as it was named, links kept.
fn script_folder(script: &str, pwd: Option<&str>) -> String {
    let here = || {
        let real = std::env::current_dir().unwrap_or_default();
        pwd.filter(|pwd| {
            fs::canonicalize(pwd)
                .is_ok_and(|named| fs::canonicalize(&real).is_ok_and(|r| r == named))
        })
        .map_or_else(|| real.to_string_lossy().into_owned(), str::to_owned)
    };
    if script.contains('/') {
        sb_js::path::resolve(&[&sb_js::path::dirname(script)], here)
    } else {
        // A shell gives a script found on `PATH` its whole name; a program may be given less.
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.to_string_lossy().into_owned()))
            .unwrap_or_else(here)
    }
}

/// What `process.execPath` would be in the Node that `node` names.
fn exec_path(node: &str, search: Option<&OsString>) -> String {
    let found = if node.contains('/') {
        Some(Path::new(node).to_path_buf())
    } else {
        search.and_then(|search| {
            std::env::split_paths(search)
                .map(|dir| dir.join(node))
                .find(|file| !sb_door::is_missing_node(file.as_os_str(), None) && file.is_file())
        })
    };
    let Some(found) = found else {
        return node.to_owned();
    };
    // A script that stands for Node knows which Node it starts.
    let mut start = [0_u8; 2];
    let is_script = fs::File::open(&found)
        .and_then(|mut file| io::Read::read_exact(&mut file, &mut start))
        .is_ok()
        && &start == b"#!";
    if is_script
        && let Ok(said) = Command::new(&found)
            .args(["-p", "process.execPath"])
            .output()
        && said.status.success()
    {
        let path = String::from_utf8_lossy(&said.stdout).trim_end().to_owned();
        if !path.is_empty() {
            return path;
        }
    }
    fs::canonicalize(&found)
        .unwrap_or(found)
        .to_string_lossy()
        .into_owned()
}

/// The program that stands where `strada` or `strada.js` stands, told apart by its name.
pub fn program() -> i32 {
    node_signals();
    let mut args = std::env::args_os().map(|a| a.to_string_lossy().into_owned());
    let script = args.next().unwrap_or_default();
    let args: Vec<String> = args.collect();
    if script.ends_with(".js") {
        let search = std::env::var_os("PATH");
        return strada_js(&script, &exec_path("node", search.as_ref()), &args);
    }
    strada(&script, &args)
}

/// Node sets every signal back to its default when it starts, and ignores two.
fn node_signals() {
    #[cfg(unix)]
    for signal in 1..32 {
        if signal != libc::SIGKILL && signal != libc::SIGSTOP {
            let action = if signal == libc::SIGPIPE || signal == libc::SIGXFSZ {
                libc::SIG_IGN
            } else {
                libc::SIG_DFL
            };
            // SAFETY: no handler of this program is replaced, and there is one thread.
            #[allow(unsafe_code)]
            unsafe {
                libc::signal(signal, action);
            }
        }
    }
}

/// What the Windows scripts ask of the machine.
pub trait WindowsShell {
    /// `%NAME%` and `$env:NAME`, unset or set.
    fn var(&self, name: &str) -> Option<String>;
    fn set_var(&mut self, name: &str, value: &str);
    /// `if exist` and `Test-Path`.
    fn exists(&self, path: &str) -> bool;
    fn is_folder(&self, path: &str) -> bool;
    /// `where node` and `(Get-Command node).Source`.
    fn find_node(&self) -> Option<String>;
    /// `echo` and `Write-Host`: one line.
    fn line(&mut self, text: &str);
    /// The prompt, then one line of input without its ending; `None` at the end of input.
    fn ask(&mut self, prompt: &str) -> Option<String>;
    /// `[IO.Path]::GetTempPath()`.
    fn temp_path(&self) -> String;
    /// The folder the script was started from, for a relative name.
    fn current_folder(&self) -> String;
    fn make_folder(&mut self, path: &str) -> Result<(), String>;
    /// `rmdir /s /q` and `Remove-Item -Recurse -Force`.
    fn remove_folder(&mut self, path: &str);
    fn copy_file(&mut self, from: &str, to: &str) -> Result<(), String>;
    /// Copies what `from` holds into `to`, which is made if it is not there.
    fn copy_folder(&mut self, from: &str, to: &str) -> Result<(), String>;
    /// Runs `powershell.exe` with this command text and these names added to its
    /// environment; true when it leaves with 0.
    fn powershell(&mut self, command: &str, names: &[(&str, &str)]) -> bool;
    /// `& node --version 2>&1`: its lines, or why it could not be run.
    fn node_version(&mut self, node: &str) -> Result<Vec<String>, String>;
    /// Runs the launcher of the install at `root` with `node`, and gives its exit code.
    fn launch(&mut self, root: &str, node: &str, argv: &[String]) -> i32;
}

pub(crate) const NODE_VERSION: &str = "v22.18.0";

/// The arguments of `strada.cmd` and `strada.ps1` for the launcher.
pub(crate) fn launcher_argv(kind: &str, script: &str, args: &[String]) -> Vec<String> {
    let mut argv = ["--wrapper-kind", kind, "--wrapper-path", script]
        .map(str::to_owned)
        .to_vec();
    argv.extend_from_slice(args);
    argv
}

/// The architecture of the portable Node.
pub(crate) fn architecture(shell: &dyn WindowsShell) -> &'static str {
    let arm = |name| shell.var(name).is_some_and(|v| v == "ARM64");
    if arm("PROCESSOR_ARCHITECTURE") || arm("PROCESSOR_ARCHITEW6432") {
        "arm64"
    } else {
        "x64"
    }
}

/// `strada.cmd`. `script` is `%~f0`.
pub fn strada_cmd(shell: &mut dyn WindowsShell, script: &str, args: &[String]) -> i32 {
    let node = match cmd_find_node(shell) {
        Ok(node) => node,
        Err(code) => return code,
    };
    shell.set_var("NODE_EXE", &node);
    if !node.eq_ignore_ascii_case("node") {
        let here = shell.current_folder();
        let full = win32::resolve(&[&node], || here.clone());
        // `%%~dpI` without its last character.
        let dir = win32_dirname(&full);
        let dir = dir.strip_suffix('\\').unwrap_or(&dir);
        shell.set_var("NODE_DIR", dir);
        let path = shell.var("PATH").unwrap_or_default();
        if !sb_js::to_lower_case(&path).contains(&sb_js::to_lower_case(dir)) {
            shell.set_var("PATH", &format!("{dir};{path}"));
        }
    }
    shell.set_var("STRADA_NODE_PATH", &node);
    let root = win32_dirname(script);
    let root = root.strip_suffix('\\').unwrap_or(&root);
    shell.set_var("ROOT_DIR", root);
    shell.set_var(
        "SOURCE_LAUNCHER",
        &format!("{root}\\scripts\\source-launcher.mjs"),
    );
    let argv = launcher_argv("cmd", script, args);
    shell.launch(root, &node, &argv)
}

/// `%NODE_EXE%`, or the code the script leaves with.
fn cmd_find_node(shell: &mut dyn WindowsShell) -> Result<String, i32> {
    if let Some(node) = shell.var("STRADA_NODE_PATH").filter(|v| !v.is_empty()) {
        return Ok(node);
    }
    if shell.find_node().is_some() {
        return Ok("node".to_owned());
    }
    let dir = match shell.var("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        Some(local) => format!("{local}\\Strada\\node"),
        None => format!(
            "{}\\AppData\\Local\\Strada\\node",
            shell.var("USERPROFILE").unwrap_or_default()
        ),
    };
    shell.set_var("STRADA_NODE_DIR", &dir);
    let portable = format!("{dir}\\node.exe");
    if shell.exists(&portable) {
        return Ok(portable);
    }

    shell.line("");
    shell.line("Node.js is not installed on this system.");
    shell.line("Strada requires Node.js 20+ to run.");
    shell.line("");
    shell.line("Strada can download a portable Node.js automatically.");
    shell.line(&format!("It will be installed to: {dir}"));
    shell.line("This is a one-time download (~30 MB) and will NOT modify your system PATH.");
    shell.line("");
    // `set /p` leaves the variable as it was when nothing is typed.
    let typed = shell.ask("Download portable Node.js now? [Y/n] ");
    let confirm = typed
        .filter(|t| !t.is_empty())
        .or_else(|| shell.var("CONFIRM"))
        .unwrap_or_default();
    if !confirm.is_empty() {
        shell.set_var("CONFIRM", &confirm);
    }
    if confirm.eq_ignore_ascii_case("n") || confirm.eq_ignore_ascii_case("no") {
        shell.line("");
        shell.line("You can install Node.js manually from https://nodejs.org");
        shell.line("Or set STRADA_NODE_PATH to point to your node.exe");
        return Err(1);
    }

    let arch = architecture(shell);
    let zip = format!("node-{NODE_VERSION}-win-{arch}.zip");
    shell.line("");
    shell.line(&format!("Downloading Node.js {NODE_VERSION} ({arch})..."));

    let temp = format!(
        "{}\\strada-node-install",
        shell.var("TEMP").unwrap_or_default()
    );
    if shell.exists(&temp) {
        shell.remove_folder(&temp);
    }
    // A step that fails says so itself and the script goes on.
    let _ = shell.make_folder(&temp);
    let _ = shell.make_folder(&dir);
    for (name, value) in [
        ("ARCH", arch),
        ("NODE_VERSION", NODE_VERSION),
        ("ZIP_NAME", zip.as_str()),
        ("TEMP_DIR", temp.as_str()),
        ("STRADA_NODE_TMP", temp.as_str()),
        ("STRADA_NODE_ZIP", zip.as_str()),
        ("STRADA_NODE_VERSION", NODE_VERSION),
    ] {
        shell.set_var(name, value);
    }
    if !shell.powershell(CMD_NODE_DOWNLOAD_POWERSHELL, &[]) {
        shell.line("");
        shell.line("Failed to download or verify Node.js.");
        shell.line("Please install Node.js manually from https://nodejs.org");
        if shell.exists(&temp) {
            shell.remove_folder(&temp);
        }
        return Err(1);
    }

    shell.line("Extracting...");
    let extracted = format!("{temp}\\node-{NODE_VERSION}-win-{arch}");
    shell.set_var("EXTRACTED", &extracted);
    let _ = shell.copy_file(&win32_join(&[&extracted, "node.exe"]), &portable);
    for name in [
        "npm",
        "npm.cmd",
        "npx",
        "npx.cmd",
        "corepack",
        "corepack.cmd",
    ] {
        let from = format!("{extracted}\\{name}");
        if shell.exists(&from) {
            let _ = shell.copy_file(&from, &format!("{dir}\\{name}"));
        }
    }
    let modules = format!("{extracted}\\node_modules");
    if shell.exists(&modules) {
        let _ = shell.copy_folder(&modules, &format!("{dir}\\node_modules"));
    }
    if shell.exists(&temp) {
        shell.remove_folder(&temp);
    }
    shell.line(&format!("Node.js {NODE_VERSION} installed to {dir}"));
    shell.line("");
    Ok(portable)
}

/// The Windows machine itself.
pub struct SystemShell {
    env: Env,
}

impl Default for SystemShell {
    fn default() -> Self {
        SystemShell {
            env: Launcher::from_process(String::new(), String::new()).env,
        }
    }
}

impl SystemShell {
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command.env_clear().envs(&self.env);
        command
    }
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return fs::copy(from, to).map(drop);
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy_tree(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

impl WindowsShell for SystemShell {
    fn var(&self, name: &str) -> Option<String> {
        self.env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    }

    fn set_var(&mut self, name: &str, value: &str) {
        let mut found = false;
        for (key, old) in &mut self.env {
            if key.eq_ignore_ascii_case(name) {
                value.clone_into(old);
                found = true;
            }
        }
        if !found {
            self.env.insert(name.to_owned(), value.to_owned());
        }
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }

    fn is_folder(&self, path: &str) -> bool {
        Path::new(path).is_dir()
    }

    fn find_node(&self) -> Option<String> {
        let search = self.var("PATH")?;
        std::env::split_paths(&search)
            .map(|dir| dir.join("node.exe"))
            .find(|file| file.is_file())
            .map(|file| file.to_string_lossy().into_owned())
    }

    fn line(&mut self, text: &str) {
        println!("{text}");
    }

    fn ask(&mut self, prompt: &str) -> Option<String> {
        use std::io::Write;
        print!("{prompt}");
        let _ = io::stdout().flush();
        let mut line = String::new();
        match io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line.trim_end_matches(['\r', '\n']).to_owned()),
        }
    }

    fn temp_path(&self) -> String {
        std::env::temp_dir().to_string_lossy().into_owned()
    }

    fn current_folder(&self) -> String {
        sb_log::runtime_paths::safe_current_working_directory("\\")
    }

    fn make_folder(&mut self, path: &str) -> Result<(), String> {
        fs::create_dir_all(path).map_err(|e| e.to_string())
    }

    fn remove_folder(&mut self, path: &str) {
        let _ = fs::remove_dir_all(path);
    }

    fn copy_file(&mut self, from: &str, to: &str) -> Result<(), String> {
        fs::copy(from, to).map(drop).map_err(|e| e.to_string())
    }

    fn copy_folder(&mut self, from: &str, to: &str) -> Result<(), String> {
        copy_tree(Path::new(from), Path::new(to)).map_err(|e| e.to_string())
    }

    fn powershell(&mut self, command: &str, names: &[(&str, &str)]) -> bool {
        self.command("powershell.exe")
            .envs(names.iter().copied())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
            ])
            .arg(command)
            .status()
            .is_ok_and(|status| status.success())
    }

    fn node_version(&mut self, node: &str) -> Result<Vec<String>, String> {
        let said = self
            .command(node)
            .arg("--version")
            .output()
            .map_err(|e| e.to_string())?;
        Ok([said.stdout, said.stderr]
            .iter()
            .flat_map(|stream| {
                String::from_utf8_lossy(stream)
                    .lines()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .collect())
    }

    fn launch(&mut self, root: &str, node: &str, argv: &[String]) -> i32 {
        let exec = if node.eq_ignore_ascii_case("node") {
            self.find_node().unwrap_or_else(|| node.to_owned())
        } else {
            node.to_owned()
        };
        let mut launcher = Launcher::from_process(root.to_owned(), exec);
        launcher.env.clone_from(&self.env);
        launcher.inherit_env = false;
        launcher::main(&launcher, argv)
    }
}
