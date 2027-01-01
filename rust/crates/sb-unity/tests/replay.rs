//! Cases recorded from the original (`fixtures/sb-unity/W7-UNI1/record.ts`): `cases.json`, and
//! `heldout.json` of another seed, recorded after the port matched. `SB_HELD_OUT` names one more.

#![allow(clippy::unwrap_used)]

mod common;
mod windows_paths;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, StreamCallback,
    TokenUsage, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::memory::manager::IMemoryManager;
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, len16};
use sb_replay::{Case, Outcome, TempDir, object};
use sb_unity::agents::style::style_analysis::{StyleAnalysis, palette_from_text};
use sb_unity::agents::style::style_profile::{
    StyleProfile, describe_style_for_prompt, family_defaults, load_style_profile,
    save_style_profile,
};
use sb_unity::agents::tools::strada::analyze_project::AnalyzeProjectTool;
use sb_unity::agents::tools::strada::component_create::ComponentCreateTool;
use sb_unity::agents::tools::strada::mediator_create::MediatorCreateTool;
use sb_unity::agents::tools::strada::module_create::ModuleCreateTool;
use sb_unity::agents::tools::strada::module_folders::{
    self as folders, DeclaredFolder, LayoutLookup, NodeFs,
};
use sb_unity::agents::tools::strada::module_templates::parse_module_source_templates;
use sb_unity::agents::tools::strada::system_create::SystemCreateTool;
use sb_workspace::agents::multi::lease_code_index::{
    PublishedCodeIndex, register_checkout_code_index,
};
use sha2::{Digest, Sha256};

use common::core;
use common::memory::Memory;

// ---- values ----------------------------------------------------------------------------------------
fn s(v: &str) -> Value {
    Value::from(v)
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn b(v: bool) -> Value {
    Value::Bool(v)
}
fn f(v: f64) -> Value {
    Value::Number(v)
}
fn list(items: Vec<Value>) -> Value {
    Value::Array(items)
}
fn texts(items: &[String]) -> Value {
    list(items.iter().map(|i| s(i)).collect())
}
fn opt(v: Option<&str>) -> Value {
    v.map_or(Value::Null, s)
}
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    v.get(key).unwrap_or(&NULL)
}
fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn items(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn strings(v: &Value) -> Vec<String> {
    items(v).iter().map(text).collect()
}
fn flag(v: &Value) -> Option<bool> {
    v.as_bool()
}
fn sha(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}
fn error(name: &str, message: &str) -> Value {
    object([("name", s(name)), ("message", s(message))])
}

fn masked(value: &Value, root: &str) -> Value {
    let mut out = json::stringify(value).unwrap().to_string();
    let real = sb_log::node_fs::canonicalize(root)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    for spelled in [real.as_str(), root] {
        out = sb_replay::mask_root(&out, spelled, "$T");
    }
    let mut stamp = sb_js::Regex::new(r"Analyzed: \d{4}-\d\d-\d\d \d\d:\d\d:\d\d", "g").unwrap();
    let out = stamp.replace(&out, "Analyzed: $$NOW").unwrap();
    json::parse(&out).unwrap()
}

// ---- logs ------------------------------------------------------------------------------------------
const MARK: &str = "replay mark";

fn mark() {
    sb_log::get_logger_safe().debug(MARK, None).unwrap();
}

fn logged() -> Value {
    let all = sb_log::get_log_ring_buffer();
    let from = all
        .iter()
        .rposition(|e| e.message.to_string_lossy() == MARK)
        .map_or(0, |i| i + 1);
    list(
        all.iter()
            .skip(from)
            .map(|e| {
                list(vec![
                    s(e.level.name()),
                    js(&e.message),
                    e.meta.clone().map_or(Value::Null, Value::Object),
                ])
            })
            .collect(),
    )
}

// ---- worlds ----------------------------------------------------------------------------------------
fn build(root: &str, steps: &Value) {
    for step in items(steps) {
        if let Some(kind) = step.get("core") {
            match text(kind).as_str() {
                "layout" => core::install_layout(root, true, false),
                "config-only" => core::install_layout(root, false, false),
                "decl" => core::install_declaration(root),
                "templates" => core::install_templates(root, core::TEMPLATES_SOURCE),
                "manifest" => common::put(root, &format!("{}/package.json", core::ROOT), "{}"),
                _ => std::fs::create_dir_all(Path::new(root).join(core::ROOT)).unwrap(),
            }
        } else if let Some(edits) = step.get("templates") {
            let mut source = core::TEMPLATES_SOURCE.to_owned();
            for edit in items(edits) {
                let pair = strings(edit);
                source = source.replacen(&pair[0], &pair[1], 1);
            }
            core::install_templates(root, &source);
        } else if let Some(file) = step.get("file") {
            let body = step.get("text").map(text).unwrap_or_default();
            common::put(root, &text(file), &body);
        } else if let Some(dir) = step.get("dir") {
            std::fs::create_dir_all(Path::new(root).join(text(dir))).unwrap();
        } else {
            let mut to = text(field(step, "to")).replace("$T", root);
            // The recording's folder outside the project is Unix's: Windows' own stands in.
            if cfg!(windows) && to == "/usr" {
                to = std::env::var("SystemRoot").unwrap();
            }
            common::link(root, &text(field(step, "link")), &to);
        }
    }
}

fn tree(root: &str) -> Value {
    list(
        common::tree(root)
            .into_iter()
            .map(|(name, body)| {
                // The stand-in for `/usr` below, as the recording names it.
                let body = match body {
                    Some(to)
                        if cfg!(windows)
                            && name.ends_with(" ->")
                            && std::env::var("SystemRoot").as_ref() == Ok(&to) =>
                    {
                        Some("/usr".to_owned())
                    }
                    body => body,
                };
                list(vec![s(&name), opt(body.as_deref())])
            })
            .collect(),
    )
}

// ---- tools -----------------------------------------------------------------------------------------
struct Index {
    calls: Rc<RefCell<Vec<Value>>>,
    down: bool,
}

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for Index {
    async fn index_file(&self, file_path: &str, content: &str) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push(list(vec![s("index"), s(file_path), s(&sha(content))]));
        if self.down {
            return Err(AppError::new("index is down"));
        }
        Ok(())
    }

    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push(list(vec![s("remove"), s(file_path)]));
        Ok(())
    }
}

fn tool(kind: &str, memory: Option<Rc<dyn IMemoryManager>>) -> Box<dyn IToolBase> {
    match kind {
        "component" => Box::new(ComponentCreateTool),
        "mediator" => Box::new(MediatorCreateTool),
        "system" => Box::new(SystemCreateTool),
        "module" => Box::new(ModuleCreateTool),
        _ => Box::new(AnalyzeProjectTool::new(memory)),
    }
}

fn result_value(result: &ToolExecutionResult) -> Value {
    let mut out = Object::new();
    out.insert("content", js(&result.content));
    if let Some(is_error) = result.is_error {
        out.insert("isError", b(is_error));
    }
    if let Some(metadata) = &result.metadata {
        out.insert("metadata", Value::Object(metadata.extra.clone()));
    }
    Value::Object(out)
}

fn run_tool(input: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    build(&root, field(input, "world"));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let fail = field(input, "fail").as_str().map(JsString::to_string_lossy);
    let fail = fail.unwrap_or_default();
    let index = Index {
        calls: calls.clone(),
        down: fail == "index",
    };
    let memory = fail.starts_with("cache").then(|| {
        Rc::new(Memory {
            calls: calls.clone(),
            down: fail == "cache-down",
        }) as Rc<dyn IMemoryManager>
    });
    let kind = text(field(input, "kind"));
    let given = field(input, "input")
        .as_object()
        .cloned()
        .unwrap_or_default();
    let context = ToolContext {
        project_path: root.clone(),
        working_directory: root.clone(),
        read_only: flag(field(input, "readOnly")).unwrap_or(false),
        ..ToolContext::default()
    };
    mark();
    let checkout = root.clone();
    let outcome = sb_rt::run(async move {
        let unregister = register_checkout_code_index(&checkout, Rc::new(index));
        let outcome = tool(&kind, memory).execute(given, context).await;
        unregister();
        outcome
    })
    .unwrap();
    let outcome = match outcome {
        Ok(result) => ("ok", result_value(&result)),
        Err(e) => ("err", error(&e.name, &e.message)),
    };
    let out = object([
        outcome,
        ("calls", list(calls.borrow().clone())),
        ("logs", logged()),
        ("tree", tree(&root)),
    ]);
    masked(&out, &root)
}

// ---- layouts ---------------------------------------------------------------------------------------
const COMPONENTS: [&str; 11] = [
    "Service",
    "ServiceInterface",
    "Signals",
    "Events",
    "Commands",
    "EcsSystem",
    "View",
    "EntityMediator",
    "ModuleConfig",
    "None",
    "AssemblyDefinition",
];

fn declared(folders: &[DeclaredFolder]) -> Value {
    list(
        folders
            .iter()
            .map(|d| {
                object([
                    ("path", s(&d.path)),
                    ("mandatory", b(d.mandatory)),
                    ("optional", b(d.optional)),
                    ("component", opt(d.component.as_deref())),
                ])
            })
            .collect(),
    )
}

fn layout(input: &Value) -> Outcome {
    let source = text(field(input, "source"));
    let parsed = folders::parse_declared_folders(&source)
        .and_then(|declared| Ok((declared, folders::parse_folder_owners(&source)?)));
    let (found, owners) = match parsed {
        Ok(parsed) => parsed,
        Err(e) => return Outcome::error(format!("{:?}", e.kind), e.message),
    };
    let selected = strings(field(input, "selected"));
    let mut unique: Vec<&str> = Vec::new();
    for component in &selected {
        if !unique.contains(&component.as_str()) {
            unique.push(component);
        }
    }
    let optional = strings(field(input, "optional"));
    Outcome::ok(object([
        ("folders", declared(&found)),
        (
            "owners",
            list(
                owners
                    .iter()
                    .map(|(c, o)| list(vec![s(c), opt(o.as_deref())]))
                    .collect(),
            ),
        ),
        (
            "forModule",
            texts(&folders::folders_for_module(
                &found, &unique, &optional, &owners,
            )),
        ),
        (
            "forComponent",
            list(
                COMPONENTS
                    .iter()
                    .map(|c| opt(folders::folder_for_component(&found, &owners, c)))
                    .collect(),
            ),
        ),
        ("optional", texts(&folders::optional_folder_paths(&found))),
    ]))
}

fn lookup(input: &Value) -> Outcome {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    build(&root, field(input, "world"));
    let found = match folders::read_module_layout(&root, &NodeFs).unwrap() {
        LayoutLookup::Declared(layout) => object([
            ("status", s("declared")),
            (
                "layout",
                object([
                    ("file", s(&layout.file)),
                    ("folders", declared(&layout.folders)),
                    // A `Map` is `{}` to `JSON.stringify`.
                    ("folderOwners", Value::Object(Object::new())),
                ]),
            ),
        ]),
        LayoutLookup::NotInstalled => object([("status", s("not-installed"))]),
        LayoutLookup::Incomplete => object([("status", s("incomplete"))]),
        LayoutLookup::Unreadable(reason) => {
            object([("status", s("unreadable")), ("reason", s(&reason))])
        }
    };
    let notice = folders::describe_framework_install(Some(&root), &NodeFs).unwrap();
    let out = object([("lookup", found), ("notice", opt(notice.as_deref()))]);
    Outcome::Ok(masked(&out, &root))
}

// ---- templates -------------------------------------------------------------------------------------
/// The source a case names: the given text, or Core's file with `edits` applied.
fn template_source(input: &Value) -> String {
    if let Some(source) = field(input, "source").as_str() {
        return source.to_string_lossy();
    }
    let mut units: Vec<u16> = core::TEMPLATES_SOURCE.encode_utf16().collect();
    if let Some(edits) = input.get("edits") {
        for edit in items(edits) {
            let at = field(edit, "at").as_number().unwrap() as usize;
            let drop = field(edit, "drop").as_number().unwrap() as usize;
            let new: Vec<u16> = text(field(edit, "text")).encode_utf16().collect();
            let at = at.min(units.len());
            let end = (at + drop).min(units.len());
            units.splice(at..end, new);
        }
    }
    String::from_utf16_lossy(&units)
}

/// The original throws these from the engine itself.
fn error_name(message: &str) -> &'static str {
    if message == "Invalid string length" || message.starts_with("Invalid count value") {
        "RangeError"
    } else if message.starts_with("this.parsed is not a function") {
        "TypeError"
    } else {
        "Error"
    }
}

fn templates(input: &Value) -> Outcome {
    let parsed = match parse_module_source_templates(&template_source(input), "F") {
        Ok(parsed) => parsed,
        Err(message) => {
            // A lone surrogate is written out, as `sb_replay` reads an expected message.
            let message: String = char::decode_utf16(message.units().iter().copied())
                .map(|c| match c {
                    Ok(c) => c.to_string(),
                    Err(e) => format!("<lone {:04X}>", e.unpaired_surrogate()),
                })
                .collect();
            return Outcome::error(error_name(&message), message);
        }
    };
    let whole = flag(field(input, "whole")).unwrap_or(false);
    let renders = items(field(input, "renders"))
        .iter()
        .map(|selection| {
            let pairs: Vec<(String, bool)> = items(selection)
                .iter()
                .map(|pair| (text(&items(pair)[0]), flag(&items(pair)[1]).unwrap()))
                .collect();
            let pairs: Vec<(&str, bool)> = pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
            match parsed.render("Harbor", "Game.Modules.Harbor", &pairs) {
                Ok(files) => list(
                    files
                        .iter()
                        .map(|file| {
                            let body = if whole {
                                js(&file.source)
                            } else {
                                s(&sha(&file.source.to_string_lossy()))
                            };
                            list(vec![s(&file.component), js(&file.file_name), body])
                        })
                        .collect(),
                ),
                Err(message) => object([("error", js(&message))]),
            }
        })
        .collect();
    Outcome::ok(object([
        ("options", texts(&parsed.options)),
        ("renders", list(renders)),
    ]))
}

// ---- style -----------------------------------------------------------------------------------------
struct Fake {
    provider: Value,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl Fake {
    fn answer(
        &self,
        how: &str,
        system: &JsString,
        messages: &[ConversationMessage],
    ) -> Result<ProviderResponse, AppError> {
        let Some(ConversationMessage::User(message)) = messages.first() else {
            panic!("no user message");
        };
        let UserContent::Text(user) = &message.content else {
            panic!("no text");
        };
        let user_text = user.to_string_lossy();
        let shown = if len16(&user_text) > 2000 {
            list(vec![f(len16(&user_text) as f64), s(&sha(&user_text))])
        } else {
            js(user)
        };
        self.calls.borrow_mut().push(list(vec![
            s(how),
            s(&sha(&system.to_string_lossy())),
            shown,
        ]));
        if let Some(reject) = self.provider.get("reject") {
            return Err(AppError::new(text(reject)));
        }
        Ok(ProviderResponse {
            text: field(&self.provider, "reply").as_str().unwrap().clone(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                cache_read_field: None,
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Fake {
    fn name(&self) -> String {
        "fake".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: flag(field(&self.provider, "streaming")).unwrap_or(false),
            max_tokens: 1000.0,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.answer("chat", system_prompt, &messages)
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Fake {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _on_chunk: StreamCallback,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.answer("stream", system_prompt, &messages)
    }
}

fn analyze(input: &Value) -> Outcome {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let provider = field(input, "provider");
    let provider = provider.as_object().map(|_| {
        Rc::new(Fake {
            provider: provider.clone(),
            calls: calls.clone(),
        }) as Rc<dyn IAIProvider>
    });
    let gdd = field(input, "text").as_str().unwrap().clone();
    let analysis = StyleAnalysis::new(provider, flag(field(input, "option")));
    mark();
    let analysis = sb_rt::run(async move { analysis.analyze(&gdd).await })
        .unwrap()
        .unwrap();
    let outcome = object([
        ("profile", analysis.profile.to_value()),
        ("source", s(analysis.source.as_str())),
    ]);
    Outcome::ok(object([
        ("outcome", outcome),
        ("calls", list(calls.borrow().clone())),
        ("logs", logged()),
    ]))
}

fn profile(input: &Value) -> Outcome {
    let found = StyleProfile::parse(field(input, "value").clone());
    Outcome::ok(found.map_or(Value::Null, |profile| {
        object([
            ("data", profile.to_value()),
            ("prompt", js(&describe_style_for_prompt(&profile))),
        ])
    }))
}

fn load(input: &Value) -> Outcome {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    if let Some(body) = field(input, "text").as_str() {
        common::put(&root, "style.json", &body.to_string_lossy());
    }
    let Some(loaded) = load_style_profile(&root) else {
        return Outcome::ok(object([("loaded", Value::Null)]));
    };
    save_style_profile(&root, &loaded).unwrap();
    let saved = std::fs::read_to_string(dir.join("style.json")).unwrap();
    Outcome::ok(object([
        ("loaded", loaded.to_value()),
        ("saved", s(&saved)),
    ]))
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    match case.op.as_str() {
        "schema" => {
            let tool = tool(&text(field(input, "kind")), None);
            let schema = json::stringify(&Value::Object(tool.input_schema())).unwrap();
            Outcome::ok(object([
                ("name", s(&tool.name())),
                ("description", s(&tool.description())),
                ("inputSchema", s(&schema)),
            ]))
        }
        "tool" => Outcome::Ok(run_tool(input)),
        "layout" => layout(input),
        "lookup" => lookup(input),
        "notice" => {
            let none = |at| {
                let notice = folders::describe_framework_install(at, &NodeFs).unwrap();
                opt(notice.as_deref())
            };
            Outcome::ok(list(vec![none(None), none(Some(""))]))
        }
        "templates" => templates(input),
        "palette" => {
            let found = palette_from_text(field(input, "text").as_str().unwrap()).unwrap();
            Outcome::ok(texts(&found))
        }
        "analyze" => analyze(input),
        "profile" => profile(input),
        "defaults" => Outcome::ok(list(
            [
                "toon-casual",
                "realistic",
                "pixel",
                "lowpoly",
                "painterly",
                "unspecified",
                "zzz",
            ]
            .iter()
            .map(|family| {
                let d = family_defaults(family);
                object([
                    ("widthScale", f(d.width_scale)),
                    ("headScale", f(d.head_scale)),
                    ("outlineWidth", f(d.outline_width)),
                    ("shading", s(d.shading)),
                ])
            })
            .collect(),
        )),
        "load" => load(input),
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn recorded_cases_replay() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &logs.join("log.txt")).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-unity/W7-UNI1");
    let mut files = vec![fixtures.join("cases.json")];
    let held_out = fixtures.join("heldout.json");
    if sb_replay::exists(&held_out) {
        files.push(held_out);
    }
    files.extend(std::env::var_os("SB_HELD_OUT").map(Into::into));
    for file in files {
        sb_replay::assert_replay(&file, |case| windows_paths::as_recorded(case, run(case)));
    }
}
