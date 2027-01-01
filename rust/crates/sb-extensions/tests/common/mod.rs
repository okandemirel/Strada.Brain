//! A recorded on-disk world, laid out and run against the port.

// Test code may unwrap; not every test uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::skills::types::{SkillEntry, SkillStatus, SkillTier};
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::error::SkillError;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_loader::{ToolModule, ToolModuleImporter};
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, jsre::RegExp};
use sb_replay::TempDir;
use sb_rt::Task;
use sb_sqlite::Db;

/// `git` and `which` as the recording had them.
const FAKE_WHICH: &str = "#!/bin/sh\ncase \"$1\" in sh|git) exit 0;; *) exit 1;; esac\n";

pub fn fake_git() -> String {
    let world = sb_replay::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-extensions/W7-EXT1/world.ts"),
    )
    .unwrap();
    let (_, rest) = world.split_once("export const FAKE_GIT = `").unwrap();
    let (script, _) = rest.split_once("`;\n").unwrap();
    // The template literal's escapes.
    script.replace("\\\\", "\\").replace("\\$", "$")
}

struct Tool(String);

#[async_trait(?Send)]
impl IToolBase for Tool {
    fn name(&self) -> String {
        self.0.clone()
    }
    fn description(&self) -> String {
        self.0.clone()
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Ok(ToolExecutionResult::default())
    }
}

impl ITool for Tool {}

fn tools_of(names: &Value) -> Vec<Rc<dyn ITool>> {
    names
        .as_array()
        .unwrap()
        .iter()
        .map(|n| Rc::new(Tool(text(n))) as Rc<dyn ITool>)
        .collect()
}

/// Stands for `import()`: a test module says on its first line what it exports.
pub struct Importer {
    pub bundled_dir: String,
    pub bundled: Value,
}

impl ToolModuleImporter for Importer {
    fn import(&self, entry_path: &str, _nonce: u64) -> Task<Result<ToolModule, SkillError>> {
        // Compared with `/`: on Windows the loader joins with `\`.
        let slashed = |p: &str| {
            if cfg!(windows) {
                p.replace('\\', "/")
            } else {
                p.to_owned()
            }
        };
        let prefix = format!("{}/", slashed(&self.bundled_dir));
        let result = if let Some(rest) = slashed(entry_path).strip_prefix(&prefix) {
            let name = rest.split('/').next().unwrap();
            Ok(ToolModule {
                default: None,
                tools: self.bundled.get(name).map(tools_of),
            })
        } else {
            let source = std::fs::read_to_string(entry_path).unwrap();
            let spec = source
                .lines()
                .next()
                .and_then(|line| line.strip_prefix("// SPEC "))
                .map_or_else(|| json::parse("{}").unwrap(), |s| json::parse(s).unwrap());
            match spec.get("throws") {
                Some(message) => Err(SkillError::Thrown(text(message))),
                None => Ok(ToolModule {
                    default: spec.get("default").map(tools_of),
                    tools: spec.get("tools").map(tools_of),
                }),
            }
        };
        let task = Task::pending();
        task.settle(result);
        task
    }
}

pub fn text(value: &Value) -> String {
    value.as_str().map(JsString::to_string_lossy).unwrap()
}

pub fn repo() -> String {
    sb_log::node_fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned()
}

/// The `file:` URL a script imports `path` by: `file:///C:/…` on Windows, where `file://C:\…`
/// is no URL.
pub fn file_url(path: &str) -> String {
    if cfg!(windows) {
        format!("file:///{}", path.replace('\\', "/"))
    } else {
        format!("file://{path}")
    }
}

/// A scenario's folder, its environment and what reaches it.
pub struct Sandbox {
    _dir: TempDir,
    pub t: String,
    pub world: World,
    pub calls: Rc<RefCell<Vec<String>>>,
}

impl Sandbox {
    pub fn new(files: &Value) -> Self {
        let dir = TempDir::new().unwrap();
        let t = sb_log::node_fs::canonicalize(dir.path())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        // Links are made last: Windows makes a link to a folder only when the folder is there.
        let mut links = Vec::new();
        for file in files.as_array().unwrap() {
            let path = format!("{t}/{}", text(&file.as_array().unwrap()[0]));
            let content = &file.as_array().unwrap()[1];
            if matches!(content, Value::Null) {
                std::fs::create_dir_all(&path).unwrap();
                continue;
            }
            std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
            match content.get("link") {
                Some(target) => links.push((text(target), path)),
                None => std::fs::write(&path, text(content)).unwrap(),
            }
        }
        for (target, path) in links {
            sb_log::node_fs::symlink(&target, &path).unwrap();
        }
        let bin = format!("{t}/bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (name, script) in [("git", fake_git()), ("which", FAKE_WHICH.to_owned())] {
            let path = format!("{bin}/{name}");
            std::fs::write(&path, script).unwrap();
            sb_log::node_fs::set_mode(&path, 0o755).unwrap();
        }
        let env = ProcessEnv::from_entries(vec![
            (
                "PATH".into(),
                format!("{bin}:{}", std::env::var("PATH").unwrap()),
            ),
            ("HOME".into(), format!("{t}/home")),
            ("USERPROFILE".into(), format!("{t}/home")),
            ("STRADA_HOME".into(), format!("{t}/home")),
            ("SB_LOG".into(), format!("{t}/git.log")),
        ]);
        let world = World {
            host: EnvHost::system(env.clone()),
            env,
            db: Db::spawn().unwrap(),
        };
        Sandbox {
            _dir: dir,
            t,
            world,
            calls: Rc::default(),
        }
    }

    pub fn at(&self, path: &Value) -> String {
        format!("{}/{}", self.t, text(path))
    }

    /// The value with the world's folder, the bundled folder and the clock's stamps masked.
    pub fn mask(&self, value: &Value) -> Value {
        let written = json::stringify(value).unwrap().to_string();
        let written = sb_replay::mask_root(&written, &self.t, "$T");
        let bundled = format!("{}/src/skills/bundled", repo());
        let written = sb_replay::mask_root(&written, &sb_js::path::join(&[&bundled]), "$BUNDLED");
        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let mut stamp =
            RegExp::new(&units(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z"), "g").unwrap();
        let masked = sb_js::jsre::replace(&units(&written), &mut stamp, &units("$$NOW"));
        json::parse(&String::from_utf16(&masked).unwrap()).unwrap()
    }
}

pub fn object(properties: Vec<(&str, Value)>) -> Value {
    Value::Object(properties.into_iter().collect::<Object>())
}

pub fn or_null<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

pub fn names(tools: Option<&[Rc<dyn ITool>]>) -> Value {
    or_null(tools.map(|t| {
        t.iter()
            .map(|t| Value::from(t.name().as_str()))
            .collect::<Vec<_>>()
    }))
}

pub fn status(status: SkillStatus) -> Value {
    Value::from(status.as_str())
}

pub fn tier(tier: SkillTier) -> Value {
    Value::from(tier.as_str())
}

pub fn entry(e: &SkillEntry) -> Value {
    use sb_extensions::skills::manifest::{raw_capabilities, raw_requires};
    let m = &e.manifest;
    let strings = |list: &[JsString]| {
        list.iter()
            .map(|s| Value::from(s.clone()))
            .collect::<Vec<_>>()
    };
    let _ = raw_capabilities;
    object(vec![
        // A hot-loaded name that is no text is kept as it was read.
        (
            "name",
            m.read_from
                .get("name")
                .cloned()
                .unwrap_or_else(|| m.name.as_str().into()),
        ),
        ("version", m.version.as_str().into()),
        ("description", m.description.clone().into()),
        ("author", or_null(m.author.clone())),
        ("homepage", or_null(m.homepage.as_deref())),
        ("requires", or_null(raw_requires(m))),
        (
            "capabilities",
            or_null(
                m.read_from
                    .get("capabilities")
                    .filter(|v| v.as_array().is_some())
                    .cloned(),
            ),
        ),
        (
            "inject",
            or_null(m.inject.as_ref().map(|i| Value::from(i.as_str()))),
        ),
        ("triggers", or_null(m.triggers.as_deref().map(strings))),
        ("status", status(e.status)),
        ("tier", tier(e.tier)),
        ("path", e.path.as_str().into()),
        ("gateReason", or_null(e.gate_reason.clone())),
        ("injectWithheld", or_null(e.inject_withheld.clone())),
        ("body", or_null(e.body.clone())),
    ])
}
