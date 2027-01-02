//! The Windows scripts: counterparts of the OPS-17 cases of
//! `src/tests/integration/source-launcher.test.ts`, and the ports of `strada.cmd` and
//! `strada.ps1` walked through their branches on a stand-in machine. Nothing here runs cmd or
//! PowerShell; every line a port prints is looked for in the script it comes from.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::rc::Rc;

use common::{Said, env, launcher};
use sb_js::Regex;
use sb_launcher::scripts::source_launcher::bindings::windows::CMD_NODE_DOWNLOAD_POWERSHELL;
use sb_launcher::scripts::source_launcher::path::without_verbatim_prefix;
use sb_launcher::scripts::source_launcher::{
    InstallOptions, install_command, path_env::PathUpdate,
};
use sb_launcher::strada::{SystemShell, WindowsShell, strada_cmd};
use sb_launcher::strada_ps1::{DOWNLOAD_POWERSHELL, strada_ps1};
use sb_log::runtime_paths::Platform;
use sb_replay::TempDir;
#[cfg(windows)]
use sha2::Digest as _;

fn repo_file(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join(name),
    )
    .unwrap()
}

/// The generated `strada.cmd` and `strada.ps1`.
fn generated() -> (String, String) {
    let temp = TempDir::new().unwrap();
    let home = temp.join("home");
    let local = format!("{home}/AppData/Local");
    let said = Rc::new(Said::default());
    let mut sync = |_: &str| {
        Ok(PathUpdate {
            updated: false,
            path: String::new(),
        })
    };
    install_command(
        &launcher(&temp.join("checkout"), &said),
        InstallOptions {
            platform: Some(Platform::Win32),
            env: Some(env(&[("LOCALAPPDATA", &local), ("PATH", "")])),
            home_dir: Some(home),
            launcher_path: Some("C:\\Repo\\Strada.Brain\\strada.ps1".to_owned()),
            windows_path_sync: Some(&mut sync),
            ..InstallOptions::default()
        },
    )
    .unwrap();
    let read = |name| fs::read_to_string(format!("{local}/Strada/bin/{name}")).unwrap();
    (read("strada.cmd"), read("strada.ps1"))
}

fn regex(source: &str, flags: &str) -> Regex {
    Regex::new(source, flags).unwrap()
}

fn lines(source: &str) -> Vec<&str> {
    source
        .split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .collect()
}

#[test]
fn do_not_enable_delayed_expansion_it_strips_every_from_arguments_and_paths() {
    for (name, source) in [
        ("strada.cmd", repo_file("strada.cmd")),
        ("generated strada.cmd", generated().0),
    ] {
        let code = lines(&source)
            .into_iter()
            .filter(|l| !l.trim_start().starts_with("::"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !regex("EnableDelayedExpansion", "i").test(&code).unwrap(),
            "{name}"
        );
        assert!(!regex("![A-Za-z_]\\w*!", "").test(&code).unwrap(), "{name}");
    }
}

#[test]
fn never_put_the_launch_directory_on_path_for_a_bare_node_found_on_path() {
    for (name, source) in [
        ("strada.cmd", repo_file("strada.cmd")),
        ("generated strada.cmd", generated().0),
    ] {
        let all = lines(&source);
        let mut bare = regex("^if \\/i \"%NODE_EXE%\"==\"node\" goto :\\S+$", "");
        let mut add = regex("set \"PATH=%N(?:ODE_)?DIR%;%PATH%\"", "");
        let skip = all.iter().position(|l| bare.test(l).unwrap());
        let prepend = all.iter().position(|l| add.test(l).unwrap());
        assert!(skip.is_some(), "{name}: no bare-node guard");
        assert!(prepend > skip, "{name}: no PATH prepend");
    }
    // And the port: a `node` from `PATH` leaves `PATH` as it was.
    let mut machine = Machine::with(&[("PATH", "C:\\bin")]);
    machine.node_on_path = true;
    strada_cmd(&mut machine, "C:\\repo\\strada.cmd", &[]);
    assert_eq!(machine.variables["PATH"], "C:\\bin");
}

/// Just enough of cmd.exe to follow the download branch: `%VAR%` is expanded when a line is
/// read, then its `&`-joined commands run.
fn simulate_cmd_download(
    source: &str,
    start: &[(&str, &str)],
) -> (HashMap<String, String>, Option<String>) {
    let mut variables: HashMap<String, String> = start
        .iter()
        .map(|(k, v)| (k.to_uppercase(), (*v).to_owned()))
        .collect();
    let joined = regex("\\^\\r?\\n", "g").replace(source, "").unwrap();
    let all = lines(&joined);
    let begin = all
        .iter()
        .position(|l| l.starts_with("set \"ARCH=x64\""))
        .expect("no download branch");
    for raw in &all[begin..] {
        if raw.trim_start().starts_with("::") {
            continue;
        }
        let line = regex("%([A-Za-z_]\\w*)%", "g")
            .replace_with(raw, |found| {
                let name = found.groups[1].clone().unwrap().to_uppercase();
                variables.get(&name).cloned().unwrap_or_default()
            })
            .unwrap();
        if regex("^\\s*powershell\\.exe\\s", "i").test(&line).unwrap() {
            let command = regex("-Command\\s+\"(.*)\"\\s*$", "")
                .exec(&line)
                .unwrap()
                .and_then(|c| c.groups[1].clone());
            return (variables, command);
        }
        for statement in line.split(" & ") {
            let condition = regex("^\\s*if \"([^\"]*)\"==\"([^\"]*)\" (.*)$", "")
                .exec(statement)
                .unwrap();
            let body = match condition {
                Some(c) if c.groups[1] == c.groups[2] => c.groups[3].clone().unwrap(),
                Some(_) => String::new(),
                None => statement.to_owned(),
            };
            if let Some(set) = regex("^\\s*set \"([^=]+)=(.*)\"\\s*$", "")
                .exec(&body)
                .unwrap()
            {
                variables.insert(
                    set.groups[1].clone().unwrap().to_uppercase(),
                    set.groups[2].clone().unwrap(),
                );
            }
        }
    }
    (variables, None)
}

#[test]
fn the_cmd_launchers_hand_powershell_a_temp_with_a_quote_through_its_environment() {
    assert!(!CMD_NODE_DOWNLOAD_POWERSHELL.contains(['%', '"']));
    let temp = "C:\\Users\\O'Brien\\AppData\\Local\\Temp";
    let start = [
        ("TEMP", temp),
        ("LOCALAPPDATA", "C:\\Users\\O'Brien\\AppData\\Local"),
        ("PROCESSOR_ARCHITECTURE", "AMD64"),
    ];
    for (name, source) in [
        ("strada.cmd", repo_file("strada.cmd")),
        ("generated strada.cmd", generated().0),
    ] {
        let (variables, command) = simulate_cmd_download(&source, &start);
        assert_eq!(
            command.as_deref(),
            Some(CMD_NODE_DOWNLOAD_POWERSHELL),
            "{name}"
        );
        assert_eq!(
            variables["STRADA_NODE_TMP"],
            format!("{temp}\\strada-node-install")
        );
        assert_eq!(variables["STRADA_NODE_ZIP"], "node-v22.18.0-win-x64.zip");
        assert_eq!(variables["STRADA_NODE_VERSION"], "v22.18.0");
    }
    // And the port.
    let mut machine = Machine::with(&start);
    strada_cmd(&mut machine, "C:\\repo\\strada.cmd", &[]);
    assert_eq!(machine.ran, [CMD_NODE_DOWNLOAD_POWERSHELL]);
    assert_eq!(
        machine.variables["STRADA_NODE_TMP"],
        format!("{temp}\\strada-node-install")
    );
}

#[test]
fn every_launcher_extracts_the_portable_node_only_after_checking_it_against_the_releases_shasums256_txt()
 {
    let (_, ps1) = generated();
    let repo_ps1 = repo_file("strada.ps1");
    for (name, source) in [
        (
            "strada.cmd / generated strada.cmd",
            CMD_NODE_DOWNLOAD_POWERSHELL,
        ),
        ("strada.ps1", repo_ps1.as_str()),
        ("generated strada.ps1", ps1.as_str()),
        ("the port of strada.ps1", DOWNLOAD_POWERSHELL),
    ] {
        let at = |pattern: &str| regex(pattern, "").exec(source).unwrap().map(|c| c.index);
        let sums = at("Invoke-WebRequest[^\\n]*SHASUMS256\\.txt");
        let hash = at("SHA256\\]::Create\\(\\)\\.ComputeHash\\(");
        let mismatch = at("-ne \\$expected\\w*\\)\\s*\\{\\s*throw\\b");
        let extract = at("ExtractToDirectory\\(");
        assert!(sums.is_some(), "{name}: SHASUMS256.txt is never downloaded");
        assert!(hash > sums, "{name}: the zip is never hashed");
        assert!(
            mismatch > hash,
            "{name}: a mismatch does not stop the install"
        );
        assert!(extract > mismatch, "{name}: extracted before it is checked");
        assert!(
            at("if\\s*\\(-not \\$expected\\w*\\)\\s*\\{\\s*throw\\b").is_some(),
            "{name}"
        );
        assert!(at("Get-FileHash\\s+-").is_none(), "{name}");
        assert!(at("Expand-Archive\\s+-").is_none(), "{name}");
    }
    for (name, source) in [("strada.ps1", &repo_ps1), ("generated strada.ps1", &ps1)] {
        let release = |pattern: &str| {
            regex(pattern, "i")
                .exec(source)
                .unwrap()
                .and_then(|c| c.groups[1].clone())
        };
        let zip = release("https:\\/\\/nodejs\\.org\\/dist\\/(\\$\\{?\\w+\\}?)\\/\\$\\{?zip");
        let sums =
            release("https:\\/\\/nodejs\\.org\\/dist\\/(\\$\\{?\\w+\\}?)\\/SHASUMS256\\.txt");
        assert!(zip.is_some(), "{name}");
        assert_eq!(sums, zip, "{name}");
    }
    assert!(CMD_NODE_DOWNLOAD_POWERSHELL.contains("Invoke-WebRequest -Uri ($base+$zip)"));
    assert!(
        CMD_NODE_DOWNLOAD_POWERSHELL.contains("Invoke-WebRequest -Uri ($base+'SHASUMS256.txt')")
    );
}

// ----- the two ports, branch by branch -----

#[derive(Default)]
struct Machine {
    variables: HashMap<String, String>,
    files: HashSet<String>,
    folders: HashSet<String>,
    node_on_path: bool,
    /// Whether each search for Node began in the current folder.
    looked_here: RefCell<Vec<bool>>,
    answer: Option<String>,
    download_fails: bool,
    version: Option<Result<Vec<String>, String>>,
    said: Vec<String>,
    asked: Vec<String>,
    ran: Vec<String>,
    copied: Vec<(String, String)>,
    removed: Vec<String>,
    launched: Vec<(String, String, Vec<String>)>,
}

impl Machine {
    fn with(variables: &[(&str, &str)]) -> Self {
        Machine {
            variables: env(variables),
            ..Machine::default()
        }
    }
}

impl WindowsShell for Machine {
    fn var(&self, name: &str) -> Option<String> {
        self.variables.get(name).cloned()
    }

    fn set_var(&mut self, name: &str, value: &str) {
        self.variables.insert(name.to_owned(), value.to_owned());
    }

    fn exists(&self, path: &str) -> bool {
        self.files.contains(path) || self.folders.contains(path)
    }

    fn is_folder(&self, path: &str) -> bool {
        self.folders.contains(path)
    }

    fn find_node(&self, here: bool) -> Option<String> {
        self.looked_here.borrow_mut().push(here);
        self.node_on_path.then(|| "C:\\node\\node.exe".to_owned())
    }

    fn line(&mut self, text: &str) {
        self.said.push(text.to_owned());
    }

    fn ask(&mut self, prompt: &str) -> Option<String> {
        self.asked.push(prompt.to_owned());
        self.answer.clone()
    }

    fn temp_path(&self) -> String {
        "C:\\Temp\\".to_owned()
    }

    fn current_folder(&self) -> String {
        "C:\\launch".to_owned()
    }

    fn make_folder(&mut self, _path: &str) -> Result<(), String> {
        Ok(())
    }

    fn remove_folder(&mut self, path: &str) {
        self.removed.push(path.to_owned());
    }

    fn copy_file(&mut self, from: &str, to: &str) -> Result<(), String> {
        self.copied.push((from.to_owned(), to.to_owned()));
        Ok(())
    }

    fn copy_folder(&mut self, from: &str, to: &str) -> Result<(), String> {
        self.copied.push((from.to_owned(), to.to_owned()));
        Ok(())
    }

    fn powershell(&mut self, command: &str, _names: &[(&str, &str)]) -> bool {
        self.ran.push(command.to_owned());
        !self.download_fails
    }

    fn node_version(&mut self, _node: &str) -> Result<Vec<String>, String> {
        self.version
            .clone()
            .unwrap_or_else(|| Ok(vec!["v22.18.0".to_owned()]))
    }

    fn launch(&mut self, root: &str, node: &str, argv: &[String]) -> i32 {
        self.launched
            .push((root.to_owned(), node.to_owned(), argv.to_vec()));
        9
    }
}

/// Every line said stands in the script as the text of an `echo` or a `Write-Host`, a value
/// standing for each of the script's variables.
fn said_by(script: &str, command: &str, variable: &str, said: &[String]) {
    let mut patterns = Vec::new();
    for line in lines(script) {
        let mut rest = line;
        while let Some((_, after)) = rest.split_once(command) {
            rest = after;
            let text = if command == "Write-Host " {
                rest.trim().trim_matches(['"', '\''])
            } else {
                rest.split(" & ").next().unwrap().trim_end_matches(" )")
            };
            let escaped = regex("[.*+?^${}()|[\\]\\\\]", "g")
                .replace(text, "\\$&")
                .unwrap();
            let pattern = regex(variable, "g").replace(&escaped, ".*").unwrap();
            patterns.push(regex(&format!("^{pattern}$"), ""));
        }
    }
    for line in said.iter().filter(|l| !l.is_empty()) {
        assert!(
            patterns.iter_mut().any(|p| p.test(line).unwrap()),
            "not in the script: {line}"
        );
    }
}

fn said_by_cmd(said: &[String]) {
    said_by(&repo_file("strada.cmd"), "echo ", "%\\w+%", said);
}

fn said_by_ps1(said: &[String]) {
    // `$name` and `${name}`, as they stand once the line is escaped.
    said_by(
        &repo_file("strada.ps1"),
        "Write-Host ",
        r"\\\$(?:\\\{)?\w+(?:\\\})?",
        said,
    );
}

const LOCAL: &str = "C:\\Users\\a\\AppData\\Local";

#[test]
fn strada_cmd_runs_the_launcher_with_the_node_it_finds() {
    let mut machine = Machine::with(&[("STRADA_NODE_PATH", "D:\\n\\node.exe"), ("PATH", "C:\\w")]);
    let code = strada_cmd(&mut machine, "C:\\repo\\strada.cmd", &["cli".to_owned()]);
    assert_eq!(code, 9);
    assert_eq!(machine.variables["PATH"], "D:\\n;C:\\w");
    let (root, node, argv) = &machine.launched[0];
    assert_eq!(root, "C:\\repo");
    assert_eq!(node, "D:\\n\\node.exe");
    assert_eq!(
        argv,
        &[
            "--wrapper-kind",
            "cmd",
            "--wrapper-path",
            "C:\\repo\\strada.cmd",
            "cli"
        ]
    );
    // A folder that `PATH` already names, whatever its case, is not put in again.
    let mut machine =
        Machine::with(&[("STRADA_NODE_PATH", "D:\\n\\node.exe"), ("PATH", "d:\\N;x")]);
    strada_cmd(&mut machine, "C:\\repo\\strada.cmd", &[]);
    assert_eq!(machine.variables["PATH"], "d:\\N;x");
}

#[test]
fn strada_cmd_asks_before_the_download_and_stops_on_a_no() {
    for (typed, set) in [
        (Some("N"), None),
        (Some("no"), None),
        (Some(""), Some("n")),
        (None, Some("NO")),
    ] {
        let mut machine = Machine::with(&[("LOCALAPPDATA", LOCAL)]);
        machine.answer = typed.map(str::to_owned);
        if let Some(set) = set {
            machine.set_var("CONFIRM", set);
        }
        assert_eq!(strada_cmd(&mut machine, "C:\\repo\\strada.cmd", &[]), 1);
        assert!(machine.ran.is_empty());
        assert!(machine.launched.is_empty());
        assert_eq!(machine.asked, ["Download portable Node.js now? [Y/n] "]);
        said_by_cmd(&machine.said);
    }
}

#[test]
fn strada_cmd_installs_the_portable_node_and_runs_it() {
    let temp = "C:\\T\\strada-node-install";
    let extracted = format!("{temp}\\node-v22.18.0-win-arm64");
    let mut machine = Machine::with(&[
        ("LOCALAPPDATA", LOCAL),
        ("TEMP", "C:\\T"),
        ("PROCESSOR_ARCHITEW6432", "ARM64"),
    ]);
    machine.files.insert(format!("{extracted}\\npm.cmd"));
    machine.folders.insert(format!("{extracted}\\node_modules"));
    assert_eq!(strada_cmd(&mut machine, "C:\\repo\\strada.cmd", &[]), 9);
    let dir = format!("{LOCAL}\\Strada\\node");
    assert_eq!(
        machine.copied,
        [
            (format!("{extracted}\\node.exe"), format!("{dir}\\node.exe")),
            (format!("{extracted}\\npm.cmd"), format!("{dir}\\npm.cmd")),
            (
                format!("{extracted}\\node_modules"),
                format!("{dir}\\node_modules")
            ),
        ]
    );
    assert_eq!(machine.launched[0].1, format!("{dir}\\node.exe"));
    said_by_cmd(&machine.said);

    let mut failing = Machine::with(&[("USERPROFILE", "C:\\Users\\a"), ("TEMP", "C:\\T")]);
    failing.download_fails = true;
    failing.folders.insert(temp.to_owned());
    assert_eq!(strada_cmd(&mut failing, "C:\\repo\\strada.cmd", &[]), 1);
    assert_eq!(failing.removed, [temp, temp]);
    assert!(failing.launched.is_empty());
    said_by_cmd(&failing.said);
}

#[test]
fn strada_ps1_finds_checks_and_runs_node() {
    let mut machine = Machine::with(&[("PATH", "C:\\w")]);
    machine.node_on_path = true;
    assert_eq!(
        strada_ps1(&mut machine, "C:\\repo\\strada.ps1", &["doctor".to_owned()]),
        9
    );
    assert_eq!(machine.variables["PATH"], "C:\\node;C:\\w");
    assert_eq!(machine.variables["STRADA_NODE_PATH"], "C:\\node\\node.exe");
    let (root, _, argv) = &machine.launched[0];
    assert_eq!(root, "C:\\repo");
    assert_eq!(
        argv,
        &[
            "--wrapper-kind",
            "powershell",
            "--wrapper-path",
            "C:\\repo\\strada.ps1",
            "doctor"
        ]
    );

    for (version, first) in [
        (
            Ok(vec!["v18.1.0".to_owned()]),
            "Strada requires Node.js 20+, but found v18.1.0",
        ),
        (Ok(Vec::new()), "Strada requires Node.js 20+, but found "),
        (
            Ok(vec!["garbage".to_owned()]),
            "Failed to verify Node.js at: C:\\node\\node.exe",
        ),
        (
            Err("gone".to_owned()),
            "Failed to verify Node.js at: C:\\node\\node.exe",
        ),
    ] {
        let mut machine = Machine::with(&[]);
        machine.node_on_path = true;
        machine.version = Some(version);
        assert_eq!(strada_ps1(&mut machine, "C:\\repo\\strada.ps1", &[]), 1);
        assert_eq!(machine.said[0], first);
        assert!(machine.launched.is_empty());
        said_by_ps1(&machine.said);
    }
}

#[test]
fn strada_ps1_downloads_unless_told_no() {
    let temp = "C:\\Temp\\strada-node-install";
    let extracted = format!("{temp}\\node-v22.18.0-win-x64");
    let dir = format!("{LOCAL}\\Strada\\node");

    let mut no = Machine::with(&[("LOCALAPPDATA", LOCAL)]);
    no.answer = Some("No".to_owned());
    assert_eq!(strada_ps1(&mut no, "C:\\repo\\strada.ps1", &[]), 1);
    assert!(no.ran.is_empty());
    said_by_ps1(&no.said);

    // Anything but a no is a yes.
    let mut yes = Machine::with(&[("LOCALAPPDATA", LOCAL)]);
    yes.answer = Some("maybe".to_owned());
    yes.folders.insert(format!("{extracted}\\node_modules"));
    yes.folders.insert(format!("{dir}\\node_modules"));
    yes.folders.insert(temp.to_owned());
    assert_eq!(strada_ps1(&mut yes, "C:\\repo\\strada.ps1", &[]), 9);
    assert_eq!(yes.ran, [DOWNLOAD_POWERSHELL]);
    // `Copy-Item -Recurse` onto a folder that is there puts it inside.
    assert_eq!(
        yes.copied.last().unwrap().1,
        format!("{dir}\\node_modules\\node_modules")
    );
    assert_eq!(yes.removed, [temp]);
    said_by_ps1(&yes.said);

    let mut failing = Machine::with(&[("LOCALAPPDATA", LOCAL)]);
    failing.download_fails = true;
    assert_eq!(strada_ps1(&mut failing, "C:\\repo\\strada.ps1", &[]), 1);
    assert!(failing.launched.is_empty());
}

#[test]
fn a_bare_node_or_forward_slashes_in_strada_ps1() {
    // `Split-Path -Parent` of `node` is empty, and `PATH` is like `**`.
    let mut bare = Machine::with(&[("STRADA_NODE_PATH", "node"), ("PATH", "C:\\w")]);
    strada_ps1(&mut bare, "C:\\repo\\strada.ps1", &[]);
    assert_eq!(bare.variables["PATH"], "C:\\w");
    let mut slashes = Machine::with(&[("STRADA_NODE_PATH", "D:/n/node.exe"), ("PATH", "C:\\w")]);
    strada_ps1(&mut slashes, "C:\\repo\\strada.ps1", &[]);
    assert_eq!(slashes.variables["PATH"], "D:\\n;C:\\w");
}

/// `-eq` has no case, `==` has.
#[test]
fn the_two_scripts_read_the_architecture_each_its_own_way() {
    let machine = || Machine::with(&[("LOCALAPPDATA", LOCAL), ("PROCESSOR_ARCHITECTURE", "arm64")]);
    let (mut ps1, mut cmd) = (machine(), machine());
    strada_ps1(&mut ps1, "C:\\repo\\strada.ps1", &[]);
    strada_cmd(&mut cmd, "C:\\repo\\strada.cmd", &[]);
    let downloading = |machine: &Machine, arch: &str| {
        let line = format!("Downloading Node.js v22.18.0 ({arch})...");
        machine.said.contains(&line)
    };
    assert!(downloading(&ps1, "arm64"));
    assert!(downloading(&cmd, "x64"));
}

/// `where` begins in the current folder and `Get-Command` does not.
#[test]
fn only_strada_cmd_looks_for_node_in_the_current_folder() {
    let mut machine = Machine::with(&[]);
    machine.node_on_path = true;
    strada_cmd(&mut machine, "C:\\repo\\strada.cmd", &[]);
    strada_ps1(&mut machine, "C:\\repo\\strada.ps1", &[]);
    // The second run finds the name the first one set.
    machine.variables.remove("STRADA_NODE_PATH");
    strada_ps1(&mut machine, "C:\\repo\\strada.ps1", &[]);
    assert_eq!(*machine.looked_here.borrow(), [true, false]);
}

#[test]
fn strada_cmd_at_the_top_of_a_drive() {
    let mut machine = Machine::with(&[]);
    machine.node_on_path = true;
    strada_cmd(&mut machine, "D:\\strada.cmd", &[]);
    assert_eq!(machine.launched[0].0, "D:\\");
    assert_eq!(
        machine.variables["SOURCE_LAUNCHER"],
        "D:\\scripts\\source-launcher.mjs"
    );
}

#[test]
fn a_real_path_is_named_as_node_names_it() {
    for (real, named) in [
        (r"\\?\C:\repo", r"C:\repo"),
        (r"\\?\UNC\server\share\repo", r"\\server\share\repo"),
        ("/repo", "/repo"),
    ] {
        assert_eq!(without_verbatim_prefix(real), named);
    }
}

/// A `node` that is a `.cmd` is found by the endings of `PATHEXT`.
#[test]
fn finds_node_by_the_endings_of_pathext() {
    let temp = TempDir::new().unwrap();
    let file = Path::new(&temp.path()).join("node.CMD");
    fs::write(&file, "").unwrap();
    let mut shell = SystemShell::default();
    shell.set_var("PATH", &temp.path());
    shell.set_var("PATHEXT", ".EXE;.CMD");
    assert_eq!(shell.find_node(false), Some(file.to_str().unwrap().into()));
    shell.set_var("PATHEXT", ".EXE");
    assert_eq!(shell.find_node(false), None);
}

/// The app is told the Node that runs, not the script that started it, and the checkout's
/// real folder. The scripts are the Windows ones; the machine is this one.
#[cfg(unix)]
#[test]
fn the_app_is_told_the_node_that_runs_and_the_real_checkout() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let temp = TempDir::new().unwrap();
    let (root, link, shim) = (temp.join("repo"), temp.join("link"), temp.join("shim"));
    fs::create_dir_all(format!("{root}/dist")).unwrap();
    fs::create_dir_all(format!("{root}/node_modules")).unwrap();
    fs::write(format!("{root}/package.json"), "{}").unwrap();
    fs::create_dir_all(format!("{root}/scripts")).unwrap();
    fs::write(format!("{root}/scripts/source-launcher.mjs"), "").unwrap();
    fs::write(
        format!("{root}/dist/index.js"),
        "require('fs').writeFileSync('told', [process.env.STRADA_NODE_PATH === process.execPath, process.env.STRADA_INSTALL_ROOT].join(' '));",
    )
    .unwrap();
    symlink(&root, &link).unwrap();
    fs::write(&shim, "#!/bin/sh\nexec node \"$@\"\n").unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let code = SystemShell::default().launch(&link, &shim, &["other".to_owned()]);
    assert_eq!(code, 0);
    let told = fs::read_to_string(format!("{root}/told")).unwrap();
    assert_eq!(told, format!("true {root}"));
}

/// A `strada.cmd` linked from another folder looks for the launcher beside the link, and
/// Node's answer to a file that is not there is exit status 1.
#[cfg(unix)]
#[test]
fn with_no_launcher_beside_it_the_windows_script_leaves_with_nodes_status() {
    let temp = TempDir::new().unwrap();
    let code = SystemShell::default().launch(&temp.path(), "node", &["other".to_owned()]);
    assert_eq!(code, 1);
}

#[test]
fn the_download_of_the_ps1_port_is_the_scripts_own_lines() {
    let script = repo_file("strada.ps1");
    let script: HashSet<&str> = lines(&script).into_iter().map(str::trim).collect();
    // What the port adds: the names come from the environment, and a `catch` that leaves.
    let added = [
        "$ErrorActionPreference = \"Stop\"",
        "$nodeVersion = $env:STRADA_NODE_VERSION",
        "$zipName = $env:STRADA_NODE_ZIP",
        "$tempDir = $env:STRADA_NODE_TMP",
        "$extractedFolder = Join-Path $tempDir \"node-${nodeVersion}-win-$env:STRADA_NODE_ARCH\"",
        "Write-Host \"Or download it yourself and set STRADA_NODE_PATH=<path-to-node.exe>\"",
        "try {",
        "catch {",
    ];
    for line in lines(DOWNLOAD_POWERSHELL).into_iter().map(str::trim) {
        assert!(
            line.is_empty() || script.contains(line) || added.contains(&line),
            "{line}"
        );
    }
}

// ----- The real PowerShell (Windows) -----

/// Runs `powershell.exe` with `env` over this process's environment; whether it left with 0,
/// and what it printed.
#[cfg(windows)]
fn powershell(options: &[&str], script: &str, env: &[(&str, &str)]) -> (bool, String) {
    let mut command = std::process::Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive"])
        .args(options)
        .args(["-Command", script])
        .stdin(std::process::Stdio::null())
        .envs(env.iter().copied());
    let output = common::finished(command);
    let mut said = String::from_utf8_lossy(&output.stdout).into_owned();
    said.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status.success(), said)
}

#[cfg(windows)]
const BYPASS: &[&str] = &["-ExecutionPolicy", "Bypass"];

/// "the .cmd download verifies the zip and refuses a mismatch (Windows)"
#[cfg(windows)]
#[test]
fn the_cmd_download_verifies_the_zip_and_refuses_a_mismatch_windows() {
    let temp = TempDir::new().unwrap();
    // The real thing, with nodejs.org replaced by local fixtures and a temp directory that
    // has a quote and spaces in it.
    let root = temp.join("strada o'brien x");
    let zip_name = "node-v22.18.0-win-x64.zip";
    let dist = format!("{root}/dist").replace('/', "\\");
    let payload = format!("{root}/payload/node-v22.18.0-win-x64").replace('/', "\\");
    fs::create_dir_all(&dist).unwrap();
    fs::create_dir_all(&payload).unwrap();
    fs::write(format!("{payload}\\node.exe"), "not really node\n").unwrap();
    let zip = format!("{dist}\\{zip_name}");
    let (ok, said) = powershell(
        BYPASS,
        "$ErrorActionPreference='Stop'; Compress-Archive -LiteralPath $env:STRADA_TEST_SRC \
         -DestinationPath $env:STRADA_TEST_ZIP",
        &[("STRADA_TEST_SRC", &payload), ("STRADA_TEST_ZIP", &zip)],
    );
    assert!(ok, "{said}");
    let sha: String = sha2::Sha256::digest(fs::read(&zip).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // Serves the fixture named by the URL's last segment instead of nodejs.org.
    let offline = "function Invoke-WebRequest { param([string]$Uri, [string]$OutFile, \
        [switch]$UseBasicParsing) Copy-Item -LiteralPath (Join-Path $env:STRADA_TEST_DIST \
        ($Uri -split '/')[-1]) -Destination $OutFile }; ";
    let script = format!("{offline}{CMD_NODE_DOWNLOAD_POWERSHELL}");
    let install = |name: &str, sums: String| {
        fs::write(format!("{dist}\\SHASUMS256.txt"), sums).unwrap();
        let work = format!("{root}\\temp o'brien {name}");
        fs::create_dir_all(&work).unwrap();
        let (ok, said) = powershell(
            BYPASS,
            &script,
            &[
                ("STRADA_TEST_DIST", &dist),
                ("STRADA_NODE_TMP", &work),
                ("STRADA_NODE_ZIP", zip_name),
                ("STRADA_NODE_VERSION", "v22.18.0"),
            ],
        );
        let extracted = Path::new(&format!("{work}\\node-v22.18.0-win-x64\\node.exe")).exists();
        (ok, extracted, said)
    };
    let other = format!("{}  node-v22.18.0-win-arm64.zip\n", "1".repeat(64));
    let (ok, extracted, said) = install("right", format!("{other}{sha}  {zip_name}\n"));
    assert!(ok && extracted, "{said}");
    let (ok, extracted, said) =
        install("wrong", format!("{other}{}  {zip_name}\n", "0".repeat(64)));
    assert!(!ok && !extracted, "{said}");
    assert!(said.contains("SHA-256 mismatch"), "{said}");
    let (ok, extracted, said) = install("missing", other);
    assert!(!ok && !extracted, "{said}");
    assert!(said.contains("SHASUMS256.txt lists no"), "{said}");
}

/// "strada.ps1 and the generated wrapper parse (Windows)"
#[cfg(windows)]
#[test]
fn strada_ps1_and_the_generated_wrapper_parse_windows() {
    let temp = TempDir::new().unwrap();
    let written = temp.join("strada.ps1").replace('/', "\\");
    fs::write(&written, generated().1).unwrap();
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("..\\..\\..\\strada.ps1");
    let parse = "$tokens = $null; $errors = $null; \
        [void][System.Management.Automation.Language.Parser]::ParseFile($env:STRADA_TEST_PS1, \
        [ref]$tokens, [ref]$errors); if ($errors.Count -gt 0) { $errors | ForEach-Object { \
        Write-Output $_.Message }; exit 1 }";
    for file in [own.to_str().unwrap(), &written] {
        assert!(Path::new(file).is_file(), "{file}");
        let (ok, said) = powershell(&[], parse, &[("STRADA_TEST_PS1", file)]);
        assert!(ok, "{file}: {said}");
    }
}

/// The portable Node download of the `.cmd` launchers against nodejs.org itself.
#[cfg(windows)]
#[test]
#[ignore = "downloads about 30 MB from nodejs.org"]
fn the_portable_node_is_fetched_from_nodejs_org() {
    let temp = TempDir::new().unwrap();
    let work = temp.join("work").replace('/', "\\");
    fs::create_dir_all(&work).unwrap();
    let (ok, said) = powershell(
        BYPASS,
        CMD_NODE_DOWNLOAD_POWERSHELL,
        &[
            ("STRADA_NODE_TMP", &work),
            ("STRADA_NODE_ZIP", "node-v22.18.0-win-x64.zip"),
            ("STRADA_NODE_VERSION", "v22.18.0"),
        ],
    );
    assert!(ok, "{said}");
    let node = format!("{work}\\node-v22.18.0-win-x64\\node.exe");
    let mut command = std::process::Command::new(&node);
    command.arg("--version").stdin(std::process::Stdio::null());
    let output = common::finished(command);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "v22.18.0");
}
