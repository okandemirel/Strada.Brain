//! The Rust side of each recorded operation.

mod convert;
mod memory_impl;
mod pure;
mod soul;
mod worlds;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_contracts::AppError;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::manager::MemoryResult;
use sb_contracts::memory::query::{RetrievalOptions, RetrievalResult};
use sb_js::json::Value;
use sb_prompt::PromptError;
use sb_replay::{Outcome, TempDir};

pub use convert::*;
#[allow(unused_imports)]
pub use worlds::{bare_deps, prompt};

/// What the collaborators were asked, in order.
pub type Calls = Rc<RefCell<Vec<Value>>>;

pub fn note(calls: &Calls, call: Vec<Value>) {
    calls.borrow_mut().push(Value::Array(call));
}

/// The stand-in memory manager.
pub struct Memory {
    pub calls: Calls,
    /// `analysis` of the world: how `getCachedAnalysis` answers.
    pub analysis: Value,
    pub cached: Value,
    pub memories: Value,
    pub recalled: Value,
}

impl Memory {
    fn cached_analysis(
        &self,
        project_path: &str,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        note(
            &self.calls,
            vec!["getCachedAnalysis".into(), project_path.into()],
        );
        Ok(match text_of(&self.analysis).as_str() {
            "throws" | "x" => return Err(AppError::new("cache down")),
            "err" => Err(AppError::new("no")),
            "none" | "absent" => Ok(None),
            "badDate" => Ok(Some(StradaProjectAnalysis {
                analyzed_at: 9e15,
                ..analysis(&self.cached)
            })),
            _ => Ok(Some(analysis(&self.cached))),
        })
    }

    fn retrieved(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        note(
            &self.calls,
            vec!["retrieve".into(), retrieval_value(&options)],
        );
        match text_of(&self.memories).as_str() {
            "throws" => Err(AppError::new("retrieve down")),
            "err" | "absent" => Ok(Err(AppError::new("no"))),
            _ => Ok(Ok(items(&self.recalled).iter().map(recall).collect())),
        }
    }
}

static LOG_DIR: OnceLock<TempDir> = OnceLock::new();

pub fn start_logger() {
    let dir = LOG_DIR.get_or_init(|| TempDir::new().unwrap());
    let file = std::path::Path::new(&dir.path()).join("replay.log");
    sb_log::logger::create_logger("debug", file.to_str().unwrap()).unwrap();
}

pub fn failed(error: PromptError) -> Outcome {
    match error {
        PromptError::Js(e) => Outcome::error(format!("{:?}", e.kind), e.message),
        PromptError::Thrown(message) => Outcome::error("Error", message),
        PromptError::InvalidTime => Outcome::error("RangeError", "Invalid time value"),
    }
}

pub fn run(op: &str, input: &Value) -> Outcome {
    let result = match op {
        "prompt" => worlds::prompt(input),
        "replay" => worlds::replay(input),
        "soul" => soul::run(input),
        _ => pure::run(op, input),
    };
    match result {
        Ok(value) => Outcome::Ok(value),
        Err(error) => failed(error),
    }
}
