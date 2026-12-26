//! The registry's tools as a Strada.MCP tool in the helper reaches them: `setToolResolver` and
//! the calls that come back.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    ToolContext, ToolExecutionResult, ToolMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_rt::{AbortController, AbortReason, Ambient, detach};

use super::client::{Helper, WeakHelper};
use super::strada::{args, done, paths_value, string_of, strings_of};
use crate::core::strada_mcp_tool_loader::{McpThrown, ToolResolver, ToolWatcher};

/// What one tool in the helper resolves names with.
pub(super) struct BrainTools {
    itself: Weak<BrainTools>,
    helper: WeakHelper,
    handle: u64,
    index: usize,
    resolver: Rc<dyn ToolResolver>,
    /// The number the helper knows the tool of a name by.
    given: RefCell<HashMap<String, u64>>,
    /// The tools by number. The registry holds them.
    tools: RefCell<HashMap<u64, Weak<dyn ITool>>>,
    /// The ones the registry let go of, until the helper has heard of it: a call may be on its way.
    leaving: RefCell<HashMap<u64, Rc<dyn ITool>>>,
    last: Cell<u64>,
    /// The calls of the tool that run now: the context of each, and the chain it was called in.
    within: RefCell<HashMap<u64, (ToolContext, Ambient)>>,
    /// The calls that came with a signal of the helper's own.
    aborts: RefCell<HashMap<u64, AbortController>>,
}

fn optional(entries: Vec<(&str, Option<Value>)>) -> Object {
    entries
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?)))
        .collect()
}

fn metadata_value(metadata: &ToolMetadata, read_only_undeclared: bool) -> Value {
    let text = |value: &Option<String>| value.as_deref().map(Value::from);
    let list = |value: &Option<Vec<String>>| value.as_deref().map(paths_value);
    optional(vec![
        ("name", Some(metadata.name.as_str().into())),
        ("description", Some(metadata.description.as_str().into())),
        ("category", Some(metadata.category.as_str().into())),
        ("riskLevel", Some(metadata.risk_level.as_str().into())),
        (
            "isReadOnly",
            (!read_only_undeclared).then(|| metadata.is_read_only.into()),
        ),
        (
            "requiresConfirmation",
            Some(metadata.requires_confirmation.into()),
        ),
        ("version", text(&metadata.version)),
        ("author", text(&metadata.author)),
        ("dependencies", list(&metadata.dependencies)),
        ("tags", list(&metadata.tags)),
    ])
    .into()
}

fn result_value(result: ToolExecutionResult) -> Value {
    let metadata = result.metadata.map(|metadata| {
        let mut out = optional(vec![
            (
                "executionTimeMs",
                metadata.execution_time_ms.map(Value::from),
            ),
            ("itemsAffected", metadata.items_affected.map(Value::from)),
            (
                "filesAffected",
                metadata.files_affected.as_deref().map(paths_value),
            ),
        ]);
        for (key, value) in metadata.extra.iter() {
            out.insert(key.clone(), value.clone());
        }
        Value::from(out)
    });
    optional(vec![
        ("content", Some(Value::String(result.content))),
        ("isError", result.is_error.map(Value::from)),
        ("metadata", metadata),
    ])
    .into()
}

fn error_value(error: &AppError) -> Value {
    optional(vec![
        ("name", Some(error.name.as_str().into())),
        ("message", Some(error.message.as_str().into())),
        ("code", error.code.as_deref().map(Value::from)),
    ])
    .into()
}

/// The context the helper's tool passed on: its data as they are there, and what never left this
/// process from the context of the call it was made for.
fn context_of(base: ToolContext, members: &Object) -> ToolContext {
    let text = |key: &str| string_of(members, key);
    ToolContext {
        project_path: text("projectPath").unwrap_or_default(),
        source_project_path: text("sourceProjectPath"),
        working_directory: text("workingDirectory").unwrap_or_default(),
        user_id: text("userId"),
        recall_user_id: text("recallUserId"),
        chat_id: text("chatId"),
        session_id: text("sessionId"),
        read_only: members.get("readOnly").and_then(Value::as_bool) == Some(true),
        user_authorized_paths: strings_of(members.get("userAuthorizedPaths")),
        ..base
    }
}

fn number(frame: &Object, key: &str) -> Option<u64> {
    let number = frame.get(key).and_then(Value::as_number)?;
    Some(number as u64)
}

impl BrainTools {
    /// `tool.setToolResolver(resolver)`.
    pub(super) fn give(
        helper: &Helper,
        handle: u64,
        index: usize,
        resolver: Rc<dyn ToolResolver>,
    ) -> Result<Rc<Self>, McpThrown> {
        let brain = Rc::new_cyclic(|itself| BrainTools {
            itself: itself.clone(),
            helper: helper.downgrade(),
            handle,
            index,
            resolver: resolver.clone(),
            given: RefCell::default(),
            tools: RefCell::default(),
            leaving: RefCell::default(),
            last: Cell::new(0),
            within: RefCell::default(),
            aborts: RefCell::default(),
        });
        for name in resolver.names() {
            brain.changed(&name);
        }
        let watcher: Rc<dyn ToolWatcher> = brain.clone();
        resolver.watch(Rc::downgrade(&watcher));
        // The helper's listeners keep `brain`, and it keeps no helper.
        let running = brain.clone();
        helper.listen(
            &format!("brain.execute:{index}"),
            handle,
            Rc::new(move |frame| running.execute(frame)),
        );
        let aborted = brain.clone();
        helper.listen(
            &format!("brain.abort:{index}"),
            handle,
            Rc::new(move |frame| {
                let controller = number(frame, "call")
                    .and_then(|call| aborted.aborts.borrow().get(&call).cloned());
                if let Some(controller) = controller {
                    controller.abort(AbortReason::Aborted);
                }
            }),
        );
        done(helper.call_setup(
            Some(&format!("resolver:{handle}:{index}")),
            "setToolResolver",
            args([
                ("handle", (handle as f64).into()),
                ("index", (index as f64).into()),
            ]),
        ))?;
        Ok(brain)
    }

    /// The tool is called; what it runs until [`leave`](Self::leave) runs for this caller.
    pub(super) fn enter(&self, call: u64, context: &ToolContext) {
        self.within
            .borrow_mut()
            .insert(call, (context.clone(), Ambient::snapshot()));
    }

    pub(super) fn leave(&self, call: u64) {
        self.within.borrow_mut().remove(&call);
    }

    /// `execute(input, context)` of a tool the helper was given.
    fn execute(self: &Rc<Self>, frame: &Object) {
        let (Some(call), Some(helper)) = (number(frame, "call"), self.helper.upgrade()) else {
            return;
        };
        let generation = helper.generation();
        let tool = number(frame, "number")
            .and_then(|number| self.tools.borrow().get(&number).and_then(Weak::upgrade));
        let empty = Object::new();
        let object = |key: &str| frame.get(key).and_then(Value::as_object).unwrap_or(&empty);
        let input = object("input").clone();
        let (base, chain) = number(frame, "within")
            .and_then(|within| self.within.borrow().get(&within).cloned())
            .unwrap_or_default();
        let mut context = context_of(base, object("context"));
        let signal = string_of(frame, "signal");
        if signal.as_deref() != Some("own") {
            context.signal = signal.map(|state| {
                let controller = AbortController::new();
                if state == "aborted" {
                    controller.abort(AbortReason::Aborted);
                }
                let signal = controller.signal().clone();
                self.aborts.borrow_mut().insert(call, controller);
                signal
            });
        }
        let brain = self.clone();
        let run = async move {
            let result = match tool {
                Some(tool) => tool.execute(input, context).await,
                None => Err(AppError::new(
                    "could not run: the tool is not there any more",
                )),
            };
            brain.aborts.borrow_mut().remove(&call);
            let answer = match result {
                Ok(result) => ("ok", result_value(result)),
                Err(error) => ("error", error_value(&error)),
            };
            if let Some(helper) = brain.helper.upgrade() {
                let members = args([("call", (call as f64).into()), answer]);
                helper.notify_only(generation, "brainAnswer", members);
            }
            Ok(())
        };
        chain.run(|| detach("brain tool in a batch", run));
    }
}

impl ToolWatcher for BrainTools {
    fn changed(&self, name: &str) {
        let Some(helper) = self.helper.upgrade() else {
            return;
        };
        let before = self.given.borrow_mut().remove(name);
        let replaced = before.and_then(|number| {
            let tool = self.tools.borrow().get(&number).and_then(Weak::upgrade)?;
            self.leaving.borrow_mut().insert(number, tool);
            Some(number)
        });
        let tool = self.resolver.get(name).map(|tool| {
            let number = self.last.get() + 1;
            self.last.set(number);
            self.given.borrow_mut().insert(name.to_owned(), number);
            self.tools.borrow_mut().insert(number, Rc::downgrade(&tool));
            let metadata = tool
                .metadata()
                .map(|metadata| metadata_value(&metadata, tool.read_only_undeclared()));
            Value::from(optional(vec![
                ("number", Some((number as f64).into())),
                ("name", Some(tool.name().as_str().into())),
                ("description", Some(tool.description().as_str().into())),
                ("inputSchema", Some(tool.input_schema().into())),
                ("metadata", metadata),
                ("isPlugin", tool.is_plugin().map(Value::from)),
            ]))
        });
        let members = args([
            ("handle", (self.handle as f64).into()),
            ("index", (self.index as f64).into()),
            ("name", name.into()),
            ("tool", tool.unwrap_or(Value::Null)),
        ]);
        let key = format!("brain:{}:{}:{name}", self.handle, self.index);
        helper.remember(Some(&key), "brainTool", members.clone());
        let heard = helper.call_async("brainTool", members);
        let Some(number) = replaced else { return };
        let brain = self.itself.clone();
        heard.react(move |_| {
            if let Some(brain) = brain.upgrade() {
                brain.tools.borrow_mut().remove(&number);
                let gone = brain.leaving.borrow_mut().remove(&number);
                drop(gone);
            }
        });
    }
}
