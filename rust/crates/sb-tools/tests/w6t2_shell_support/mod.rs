//! The recorded world of `fixtures/sb-tools/W6-TOOL2/shell-dotnet/world.ts`: a folder, calls
//! of `shell_exec`, `dotnet_build` and `dotnet_test` on it in order, with a stand-in for
//! `dotnet` first on PATH, and what was answered, started and left on disk.

// Test code may unwrap, and not every test file uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::json::{Object, Value};
use sb_js::{JsString, path};
use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec, SystemHost};
use sb_tools::agents::tools::dotnet_tools::{DotnetBuildTool, DotnetTestTool, reset_failed_builds};
use sb_tools::agents::tools::shell_exec::ShellExecTool;

pub mod calls;

/// The clock of every recording.
pub const NOW: f64 = 1_700_000_000_000.0;

#[cfg(unix)]
const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/sb-tools/W6-TOOL2/shell-dotnet/fake-dotnet.sh"
);

/// A program started by a bare name is an `.exe` on Windows, so the stand-in is compiled.
#[cfg(windows)]
fn fake_exe() -> &'static Path {
    static EXE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    EXE.get_or_init(|| {
        let source = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sb-tools/W6-TOOL2/shell-dotnet/fake-dotnet.rs"
        );
        let exe = std::env::temp_dir().join(format!("w6t2-fake-{}.exe", std::process::id()));
        let built = std::process::Command::new("rustc")
            .args(["--edition", "2021", source, "-o"])
            .arg(&exe)
            .status()
            .unwrap();
        assert!(built.success());
        exe
    })
}

/// The machine with an environment of the case's own and the clock stopped. Commands run.
pub struct TestHost {
    pub env: Vec<(String, String)>,
    pub spawns: Cell<u32>,
    /// What each spawn was given.
    pub specs: RefCell<Vec<SpawnSpec>>,
    system: SystemHost,
}

impl TestHost {
    pub fn new(env: Vec<(String, String)>) -> Rc<Self> {
        Rc::new(TestHost {
            env,
            spawns: Cell::new(0),
            specs: RefCell::default(),
            system: SystemHost::default(),
        })
    }
}

impl Host for TestHost {
    fn platform(&self) -> String {
        if cfg!(windows) { "win32" } else { "linux" }.to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn exec_path(&self) -> String {
        self.system.exec_path()
    }
    fn exists(&self, path: &str) -> bool {
        self.system.exists(path)
    }
    fn now(&self) -> f64 {
        NOW
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        self.spawns.set(self.spawns.get() + 1);
        self.specs.borrow_mut().push(spec.clone());
        self.system.spawn(spec, listener)
    }
    fn kill(&self, pid: f64, signal: &str) -> bool {
        self.system.kill(pid, signal)
    }
}

/// A folder of one test, removed when dropped. `$B` is it, `$T` the project inside.
pub struct World {
    pub base: String,
    pub root: String,
}

static NEXT: AtomicU32 = AtomicU32::new(0);

impl World {
    pub fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "w6t2-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let base = sb_log::node_fs::canonicalize(&base)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        for dir in ["project", "bin", "home", "tmp"] {
            fs::create_dir(path::join(&[&base, dir])).unwrap();
        }
        #[cfg(windows)]
        for tool in ["dotnet.exe", "git.exe"] {
            fs::copy(fake_exe(), path::join(&[&base, "bin", tool])).unwrap();
        }
        #[cfg(unix)]
        for tool in ["dotnet", "git"] {
            std::os::unix::fs::symlink(FAKE, path::join(&[&base, "bin", tool])).unwrap();
        }
        let root = path::join(&[&base, "project"]);
        World { base, root }
    }

    pub fn at(&self, under: &str) -> String {
        path::join(&[&self.root, under])
    }

    /// The environment of the recordings, then the case's own.
    pub fn env(&self, more: &[(String, String)]) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = [
            ("PATH", format!("{}/bin:/usr/bin:/bin", self.base)),
            ("HOME", format!("{}/home", self.base)),
            ("TMPDIR", format!("{}/tmp", self.base)),
            ("LANG", "en_US.UTF-8".to_owned()),
            ("TZ", "UTC".to_owned()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        // Windows' own: its PATH, its temporary folder (`os.tmpdir()`) and its shell.
        #[cfg(windows)]
        {
            let system = std::env::var("SystemRoot").unwrap();
            env[0].1 = format!("{}\\bin;{system}\\System32", self.base);
            let tmp = format!("{}\\tmp", self.base);
            for (key, value) in [
                ("TEMP", tmp.clone()),
                ("TMP", tmp),
                ("USERPROFILE", format!("{}\\home", self.base)),
                ("SystemRoot", system),
                ("ComSpec", std::env::var("ComSpec").unwrap()),
                ("PATHEXT", ".COM;.EXE;.BAT;.CMD".to_owned()),
            ] {
                env.push((key.to_owned(), value));
            }
        }
        for (key, value) in more {
            match env.iter_mut().find(|(held, _)| held == key) {
                Some((_, held)) => held.clone_from(value),
                None => env.push((key.clone(), value.clone())),
            }
        }
        env
    }

    pub fn here(&self, s: &str) -> String {
        s.replace("$T", &self.root).replace("$B", &self.base)
    }

    pub fn mask(&self, s: &str) -> String {
        // `record.ts` hides Windows' own shell, which stands under the machine's own folder.
        #[cfg(windows)]
        let s = &s.replace(&std::env::var("ComSpec").unwrap(), "$COMSPEC");
        let out = s.replace(&self.root, "$T").replace(&self.base, "$B");
        const RESULTS: &str = "strada-dotnet-test-";
        let mut parts = out.split(RESULTS);
        let mut masked = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            masked.push_str(RESULTS);
            let random = part.chars().take_while(char::is_ascii_alphanumeric).count();
            if random >= 6 {
                masked.push_str("******");
                masked.extend(part.chars().skip(6));
            } else {
                masked.push_str(part);
            }
        }
        masked
    }

    pub fn calls(&self) -> Vec<String> {
        fs::read_to_string(path::join(&[&self.base, "bin", "calls.log"]))
            .unwrap_or_default()
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    pub fn write(&self, under: &str, content: &str) {
        let at = self.at(under);
        fs::create_dir_all(path::dirname(&at)).unwrap();
        fs::write(at, content).unwrap();
    }

    pub fn build(&self, root: &str, entries: &[Value]) {
        for entry in entries {
            let at = path::join(&[root, &get_str(entry, "path").unwrap()]);
            fs::create_dir_all(path::dirname(&at)).unwrap();
            if matches!(get(entry, "dir"), Some(Value::Bool(true))) {
                fs::create_dir_all(&at).unwrap();
            } else if let Some(link) = get_str(entry, "link") {
                sb_log::node_fs::symlink(&self.here(&link), &at).unwrap();
            } else {
                let body = get_str(entry, "text").unwrap_or_default();
                fs::write(&at, self.here(&body)).unwrap();
            }
        }
    }

    pub fn set_plan(&self, plan: &Value) {
        let dir = path::join(&[&self.base, "bin", "plan"]);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let Value::Object(plan) = plan else { return };
        for (key, run) in plan.iter() {
            let file = |ext: &str| path::join(&[&dir, &format!("{key}.{ext}")]);
            for ext in ["out", "err"] {
                if let Some(text) = get_str(run, ext) {
                    fs::write(file(ext), self.here(&text)).unwrap();
                }
            }
            if let Some(Value::Number(code)) = get(run, "code") {
                fs::write(file("code"), format!("{code}")).unwrap();
            }
            if get(run, "sleep").is_some() {
                fs::write(file("sleep"), "").unwrap();
            }
            if let Some(Value::Array(entries)) = get(run, "trx") {
                fs::create_dir(file("trx")).unwrap();
                self.build(&file("trx"), entries);
            }
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

pub fn get<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.as_object().and_then(|o| o.get(name))
}

pub fn get_str(value: &Value, name: &str) -> Option<String> {
    match get(value, name) {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

pub fn text(s: impl AsRef<str>) -> Value {
    Value::String(JsString::from(s.as_ref()))
}

pub fn object(properties: Vec<(&str, Value)>) -> Value {
    let mut object = Object::new();
    for (key, value) in properties {
        if !matches!(value, Value::Undefined) {
            object.insert(key, value);
        }
    }
    Value::Object(object)
}

/// Every string of `value` through `change`, which leaves text with lone surrogates whole.
pub fn walk(value: &Value, change: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(s) => Value::String(match s.to_utf8() {
            Some(s) => JsString::from(change(&s).as_str()),
            None => {
                // The marks are ASCII, so they are found between the surrogates.
                let mut units = Vec::new();
                let mut whole = String::new();
                for read in char::decode_utf16(s.units().iter().copied()) {
                    match read {
                        Ok(c) => whole.push(c),
                        Err(lone) => {
                            units.extend(change(&whole).encode_utf16());
                            units.push(lone.unpaired_surrogate());
                            whole.clear();
                        }
                    }
                }
                units.extend(change(&whole).encode_utf16());
                JsString::from_units(units)
            }
        }),
        Value::Array(all) => Value::Array(all.iter().map(|v| walk(v, change)).collect()),
        // `-0` and its like, as the recorder writes them.
        Value::Object(all) if all.get("$js").is_some() => {
            Value::Number(sb_replay::to_number(value))
        }
        Value::Object(all) => {
            let mut out = Object::new();
            for (k, v) in all.iter() {
                out.insert(k.clone(), walk(v, change));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

pub fn result_value(result: ToolExecutionResult) -> Value {
    let metadata = result.metadata.map_or(Value::Undefined, |m| {
        let mut all = Object::new();
        for (k, v) in m.extra.iter() {
            all.insert(k.clone(), v.clone());
        }
        Value::Object(all)
    });
    object(vec![
        ("content", Value::String(result.content)),
        (
            "isError",
            result.is_error.map_or(Value::Undefined, Value::Bool),
        ),
        ("metadata", metadata),
    ])
}

pub fn tool(name: &str, host: Rc<TestHost>) -> Box<dyn IToolBase> {
    match name {
        "shell_exec" => Box::new(ShellExecTool::with_host(host)),
        "dotnet_build" => Box::new(DotnetBuildTool::with_host(host)),
        "dotnet_test" => Box::new(DotnetTestTool::with_host(host)),
        other => panic!("no tool {other}"),
    }
}

pub fn input(value: &Value) -> Object {
    match value {
        Value::Object(object) => object.clone(),
        _ => Object::new(),
    }
}

/// Every path under `dir`, in code-unit order, with what a file holds.
pub fn tree(root: &str, under: &str, out: &mut Vec<Value>) {
    let mut names: Vec<String> = fs::read_dir(path::join(&[root, under]))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| sb_js::cmp16(a, b));
    for name in names {
        let rel = if under.is_empty() {
            name
        } else {
            format!("{under}/{name}")
        };
        let at = path::join(&[root, &rel]);
        let meta = fs::symlink_metadata(&at).unwrap();
        if meta.file_type().is_symlink() {
            out.push(Value::Array(vec![text(&rel), text("link")]));
        } else if meta.is_dir() {
            out.push(Value::Array(vec![text(&rel), text("dir")]));
            tree(root, &rel, out);
        } else {
            let body = String::from_utf8_lossy(&fs::read(&at).unwrap()).into_owned();
            out.push(Value::Array(vec![text(&rel), text(body)]));
        }
    }
}

pub async fn run(scenario: Value) -> Value {
    reset_failed_builds();
    let world = World::new();
    let here = |s: &str| world.here(s);
    let empty = Value::Object(Object::new());
    let more: Vec<(String, String)> = match get(&scenario, "env") {
        Some(Value::Object(env)) => env
            .iter()
            .map(|(k, v)| (k.to_string(), here(&v.as_str().unwrap().to_string_lossy())))
            .collect(),
        _ => Vec::new(),
    };
    let host = TestHost::new(world.env(&more));
    if let Some(Value::Array(files)) = get(&scenario, "files") {
        world.build(&world.root, files);
    }
    world.set_plan(get(&scenario, "plan").unwrap_or(&empty));
    let Some(Value::Array(steps)) = get(&scenario, "steps") else {
        panic!("no steps");
    };
    let mut results = Vec::new();
    for step in steps {
        if let Some(plan) = get(step, "plan") {
            world.set_plan(plan);
        }
        let given = walk(get(step, "context").unwrap_or(&empty), &here);
        let project = get_str(&given, "projectPath").unwrap_or_else(|| world.root.clone());
        fs::create_dir_all(&project).unwrap();
        let signal = get(&given, "aborted").map(|_| {
            let controller = sb_rt::AbortController::new();
            controller.abort(sb_rt::AbortReason::Aborted);
            controller.signal().clone()
        });
        let context = ToolContext {
            project_path: project.clone(),
            working_directory: project,
            read_only: matches!(get(&given, "readOnly"), Some(Value::Bool(true))),
            source_project_path: get_str(&given, "sourceProjectPath"),
            signal,
            ..ToolContext::default()
        };
        let tool = tool(&get_str(step, "tool").unwrap(), host.clone());
        let given_input = walk(get(step, "input").unwrap(), &here);
        results.push(match tool.execute(input(&given_input), context).await {
            Ok(result) => result_value(result),
            Err(error) => object(vec![(
                "thrown",
                object(vec![
                    ("name", text(&error.name)),
                    ("message", text(&error.message)),
                ]),
            )]),
        });
    }
    let mut files = Vec::new();
    tree(&world.root, "", &mut files);
    let mut tmp = Vec::new();
    tree(&path::join(&[&world.base, "tmp"]), "", &mut tmp);
    let out = object(vec![
        ("results", Value::Array(results)),
        (
            "calls",
            Value::Array(world.calls().into_iter().map(text).collect()),
        ),
        ("tree", Value::Array(files)),
        ("tmp", Value::Array(tmp)),
    ]);
    walk(&out, &|s| world.mask(s))
}

pub fn path_exists(path: &str) -> bool {
    Path::new(path).exists()
}
