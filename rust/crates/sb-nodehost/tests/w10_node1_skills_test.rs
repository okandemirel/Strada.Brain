//! W10-NODE1: skills loaded through [`NodeToolModuleImporter`] against what the original did
//! with the same files (`fixtures/sb-nodehost/W10-NODE1`).

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::node1::{
    Log, all_cases, member, object, text, unmask, unmask_recorded, wait_for, write_files,
};
use common::{TempDir, helper};
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolMetadata};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::skills::types::{SkillManifest, SkillTier};
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::skill_loader::{DiscoveredSkill, LoaderWorld, load_skill_tools};
use sb_js::json::{Object, Value, stringify};
use sb_nodehost::helper::NodeToolModuleImporter;
use sb_rt::{AbortController, AbortReason, CancelReason, ScopeLevel, start};
use sb_sqlite::Db;

fn loader(root: &TempDir) -> LoaderWorld {
    let env = ProcessEnv::from_entries(vec![("HOME".into(), root.at("home"))]);
    let host = EnvHost::system(env.clone());
    let bundled = root.dir("bundled");
    LoaderWorld {
        world: World {
            env,
            host: host.clone(),
            db: Db::spawn().unwrap(),
        },
        importer: Rc::new(NodeToolModuleImporter::new(helper(), &bundled, host)),
        bundled_dir: bundled,
    }
}

fn skill(path: String) -> DiscoveredSkill {
    DiscoveredSkill {
        manifest: SkillManifest {
            name: "demo".to_owned(),
            version: "1".to_owned(),
            description: "d".into(),
            author: None,
            homepage: None,
            requires: None,
            capabilities: None,
            inject: None,
            triggers: None,
            read_from: Object::new(),
        },
        tier: SkillTier::Workspace,
        path,
        body: None,
    }
}

fn json(value: Option<&Value>) -> String {
    value.map_or_else(|| "-".to_owned(), |v| stringify(v).unwrap())
}

/// What the registry's type holds of a recorded `metadata`.
fn held(metadata: Option<&Value>) -> String {
    let Some(metadata) = metadata else {
        return "-".to_owned();
    };
    let text_of =
        |key: &str, other: &str| member(metadata, key).map_or_else(|| other.to_owned(), text);
    let flag = |key: &str| member(metadata, key) == Some(&Value::Bool(true));
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}",
        text_of("name", ""),
        text_of("description", ""),
        text_of("category", "custom"),
        text_of("riskLevel", "safe"),
        flag("isReadOnly"),
        flag("requiresConfirmation"),
        text_of("version", "-"),
        json(member(metadata, "tags")),
    )
}

fn shown(metadata: Option<ToolMetadata>) -> String {
    let Some(m) = metadata else {
        return "-".to_owned();
    };
    let tags = m.tags.map(|tags| {
        Value::from(
            tags.iter()
                .map(|t| Value::from(t.as_str()))
                .collect::<Vec<_>>(),
        )
    });
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}",
        m.name,
        m.description,
        m.category.as_str(),
        m.risk_level.as_str(),
        m.is_read_only,
        m.requires_confirmation,
        m.version.unwrap_or_else(|| "-".to_owned()),
        json(tags.as_ref()),
    )
}

fn expected_load(result: &Value) -> Vec<String> {
    if let Some(error) = member(result, "error") {
        return vec![format!("error: {}", text(error))];
    }
    member(result, "tools")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|tool| {
            if let Some(declared) = member(tool, "declaredReadOnly") {
                let name = text(member(tool, "name").unwrap());
                return format!("{name} read-only {:?}", declared.as_bool());
            }
            format!(
                "{} / {} / {} / {} / {}",
                text(member(tool, "name").unwrap()),
                member(tool, "description").map(text).unwrap_or_default(),
                json(member(tool, "inputSchema").or(Some(&Value::from(Object::new())))),
                held(member(tool, "metadata")),
                member(tool, "isPlugin") == Some(&Value::Bool(true)),
            )
        })
        .collect()
}

/// The `isReadOnly` a tool declares, where that is a boolean.
fn actual_declared(tools: &[Rc<dyn ITool>]) -> Vec<String> {
    let of = |tool: &Rc<dyn ITool>| {
        let declared = tool.metadata().filter(|_| !tool.read_only_undeclared());
        let flag = declared.map(|m| m.is_read_only);
        format!("{} read-only {flag:?}", tool.name())
    };
    tools.iter().map(of).collect()
}

fn actual_load(tools: &[Rc<dyn ITool>]) -> Vec<String> {
    tools
        .iter()
        .map(|tool| {
            format!(
                "{} / {} / {} / {} / {}",
                tool.name(),
                tool.description(),
                json(Some(&Value::from(tool.input_schema()))),
                shown(tool.metadata()),
                tool.is_plugin() == Some(true),
            )
        })
        .collect()
}

/// The recorded outcome of a call as `ToolExecutionResult` holds it: a `content` that is no text
/// is its JSON, `isError` is its truth, and `metadata` has the typed members first.
fn expected_call(result: &Value) -> String {
    if let Some(thrown) = member(result, "thrown") {
        return format!(
            "thrown {} {} {}",
            text(member(thrown, "name").unwrap()),
            json(member(thrown, "message")),
            json(member(thrown, "code")),
        );
    }
    let result = member(result, "result").unwrap();
    let content = match member(result, "content") {
        None => Value::from(""),
        Some(Value::String(s)) => Value::String(s.clone()),
        Some(other) => Value::from(stringify(other).unwrap().as_str()),
    };
    let is_error = member(result, "isError").map(|flag| match flag {
        Value::Bool(flag) => *flag,
        Value::Number(n) => *n != 0.0,
        Value::String(s) => !s.units().is_empty(),
        other => !matches!(other, Value::Null),
    });
    let mut metadata: Vec<String> = member(result, "metadata")
        .map(|m| {
            object(m)
                .iter()
                .map(|(k, v)| format!("{}={}", k.to_string_lossy(), json(Some(v))))
                .collect()
        })
        .unwrap_or_default();
    metadata.sort();
    format!("{} {is_error:?} {metadata:?}", json(Some(&content)))
}

/// The one reason of the recordings that is no error is a `CancelReason`.
fn reason(step: &Value) -> AbortReason {
    let Some(reason) = member(step, "reason") else {
        return AbortReason::Aborted;
    };
    if let Some(message) = member(reason, "error") {
        return AbortReason::Other(text(message).into());
    }
    let cancel = CancelReason::ParentCancelled {
        root_cause: Rc::new(CancelReason::HardTimeout {
            scope: ScopeLevel::Task,
        }),
    };
    AbortReason::Cancelled(Rc::new(cancel))
}

async fn actual_call(tool: &Rc<dyn ITool>, step: &Value, root: &str) -> String {
    let mut context = ToolContext {
        project_path: root.to_owned(),
        working_directory: root.to_owned(),
        ..ToolContext::default()
    };
    if let Some(given) = member(step, "context") {
        let of = |key: &str| member(given, key).map(text);
        context = ToolContext {
            project_path: of("projectPath").unwrap_or_default(),
            source_project_path: of("sourceProjectPath"),
            working_directory: of("workingDirectory").unwrap_or_default(),
            read_only: member(given, "readOnly") == Some(&Value::Bool(true)),
            user_id: of("userId"),
            recall_user_id: of("recallUserId"),
            chat_id: of("chatId"),
            session_id: of("sessionId"),
            user_authorized_paths: member(given, "userAuthorizedPaths")
                .and_then(Value::as_array)
                .map(|paths| paths.iter().map(text).collect()),
            ..ToolContext::default()
        };
    }
    let controller = AbortController::new();
    let abort_after = member(step, "abortAfter").map(text);
    let signal = member(step, "signal").map(text);
    if signal.is_some() || abort_after.is_some() {
        context.signal = Some(controller.signal().clone());
    }
    if signal.as_deref() == Some("aborted") {
        controller.abort(reason(step));
    }
    let input = member(step, "input").cloned();
    let tool = tool.clone();
    let running = start(async move {
        match input {
            Some(Value::Null) => tool.execute_raw(&Value::Null, &context).unwrap().await,
            Some(given) => tool.execute(object(&given).clone(), context).await,
            None => tool.execute(Object::new(), context).await,
        }
    });
    if let Some(marker) = abort_after {
        wait_for(&format!("{root}/{marker}")).await;
        controller.abort(reason(step));
    }
    match running.await {
        Err(error) => format!(
            "thrown {} {} {}",
            error.name,
            json(Some(&Value::from(error.message.as_str()))),
            json(error.code.as_deref().map(Value::from).as_ref()),
        ),
        Ok(result) => {
            let mut metadata = Vec::new();
            if let Some(m) = result.metadata {
                let mut put = |k: &str, v: Value| metadata.push(format!("{k}={}", json(Some(&v))));
                if let Some(v) = m.execution_time_ms {
                    put("executionTimeMs", v.into());
                }
                if let Some(v) = m.items_affected {
                    put("itemsAffected", v.into());
                }
                if let Some(v) = m.files_affected {
                    let files: Vec<Value> = v.iter().map(|f| Value::from(f.as_str())).collect();
                    put("filesAffected", files.into());
                }
                for (k, v) in m.extra.iter() {
                    put(&k.to_string_lossy(), v.clone());
                }
            }
            metadata.sort();
            format!(
                "{} {:?} {metadata:?}",
                json(Some(&Value::String(result.content))),
                result.is_error
            )
        }
    }
}

/// The two values of the recordings that are this system's own, read back as they were written
/// on Linux: Node on Windows names a rootless path on the current drive, as it opens it; and the
/// `commonjs` skill's `__filename.split("/").pop()` cuts nothing off a path with `\` there.
fn as_recorded(actual: String, root: &str) -> String {
    if !cfg!(windows) {
        return actual;
    }
    let file = format!(r"{root}\demo\index.js").replace('\\', r"\\");
    if let Some(rest) = actual.strip_prefix(&format!(r#""function {file}""#)) {
        return format!(r#""function index.js"{rest}"#);
    }
    const OPENED: &str = r":\\nowhere\\at\\all.txt";
    let drive = |before: &str| {
        before
            .strip_suffix(|c: char| c.is_ascii_alphabetic())
            .map(str::to_owned)
    };
    match actual.split_once(OPENED).map(|(a, z)| (drive(a), z)) {
        Some((Some(before), after)) => format!("{before}/nowhere/at/all.txt{after}"),
        _ => actual,
    }
}

fn warnings(log: &[Value]) -> Vec<String> {
    log.iter()
        .filter(|l| member(l, "level").map(text).as_deref() == Some("warn"))
        .map(|l| text(member(l, "message").unwrap()))
        .collect()
}

#[test]
fn every_recorded_skill_loads_and_runs_as_it_did() {
    let mut log = Log::new();
    for recorded in all_cases() {
        replay(&recorded, &mut log);
    }
}

fn replay(recorded: &Value, log: &mut Log) {
    for (name, case) in object(member(recorded, "skills").unwrap()).iter() {
        let name = name.to_string_lossy();
        let root = TempDir::new("node1-skill");
        let at = root.path().to_str().unwrap().to_owned();
        write_files(&root, "demo/", member(case, "files").unwrap());
        let expected = unmask_recorded(
            member(case, "expected").unwrap(),
            &at,
            &[
                "<root>/demo/index.js",
                "<root>/demo/index.ts",
                "<root>/demo/helper",
            ],
        );
        let results = member(&expected, "results")
            .and_then(Value::as_array)
            .unwrap()
            .to_vec();
        let steps = member(case, "steps")
            .and_then(Value::as_array)
            .unwrap()
            .to_vec();
        let case_name = name.clone();
        let declared = member(case, "declared").is_some();
        sb_rt::run(async move {
            let loader = loader(&root);
            let mut tools: Vec<Rc<dyn ITool>> = Vec::new();
            let mut old = Vec::new();
            for (number, (step, result)) in steps.iter().zip(&results).enumerate() {
                let step = unmask(step, &at);
                let at_step = format!("{case_name} step {number}");
                match text(member(&step, "op").unwrap()).as_str() {
                    "env" => {
                        let env = &loader.world.env;
                        for (name, value) in object(member(&step, "set").unwrap()).iter() {
                            env.set(&name.to_string_lossy(), &text(value));
                        }
                        let gone = member(&step, "remove").and_then(Value::as_array).unwrap();
                        for name in gone {
                            env.remove(&text(name));
                        }
                    }
                    "write" => write_files(&root, "demo/", member(&step, "files").unwrap()),
                    "load" => {
                        let loaded = load_skill_tools(loader.clone(), skill(root.at("demo"))).await;
                        let actual = match loaded {
                            Ok(loaded) => {
                                old = std::mem::replace(&mut tools, loaded);
                                if declared {
                                    actual_declared(&tools)
                                } else {
                                    actual_load(&tools)
                                }
                            }
                            Err(e) => vec![format!("error: {e}")],
                        };
                        assert_eq!(actual, expected_load(result), "{at_step}");
                    }
                    op => {
                        let wanted = text(member(&step, "tool").unwrap());
                        let list = if op == "oldCall" { &old } else { &tools };
                        let tool = list.iter().find(|t| t.name() == wanted).unwrap();
                        let actual = as_recorded(actual_call(tool, &step, &at).await, &at);
                        assert_eq!(actual, expected_call(result), "{at_step}");
                    }
                }
            }
        })
        .unwrap();
        let expected_logs = member(&expected, "logs").and_then(Value::as_array).unwrap();
        assert_eq!(warnings(&log.take()), warnings(expected_logs), "{name}");
    }
}
