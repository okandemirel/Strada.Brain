//! `memory/unified/consolidation-engine.ts`: clusters similar memories per tier, summarizes
//! them, soft-deletes the originals with a log, and undoes.

mod cluster_planner;
mod cycle_runner;
mod merge_executor;
mod ownership;
mod repository;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::EmbeddingFn;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_log::Level;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_sqlite::{Db, DbError, Handle};

use super::agentdb_sqlite::{RowError, SharedEntries, thrown};
use super::agentdb_vector::MemoryVectorStore;
use super::consolidation_types::ConsolidationConfig;
use super::kind_name;
use crate::memory::text_index::TextIndex;

pub use merge_executor::ClusterOutcome;
pub use ownership::{
    OwnedRow, SummaryOwnership, entry_ownership, ownership_key, summary_ownership,
};

#[derive(Clone, Debug, thiserror::Error)]
pub enum ConsolidationError {
    /// An `Error` with this message.
    #[error("{0}")]
    Error(String),
    #[error("{0}")]
    Type(String),
    #[error("{}", .0.message)]
    App(AppError),
    #[error("{}", .0.message())]
    Db(DbError),
    #[error("{}", .0.message)]
    Js(JsError),
}

impl ConsolidationError {
    /// `String(error)`.
    pub fn thrown(&self) -> String {
        let name = match self {
            Self::Error(_) => "Error",
            Self::Type(_) => "TypeError",
            Self::App(e) => &e.name,
            Self::Db(e) => e.name(),
            Self::Js(e) => kind_name(e.kind),
        };
        thrown(name, &self.to_string())
    }
}

impl From<AppError> for ConsolidationError {
    fn from(error: AppError) -> Self {
        Self::App(error)
    }
}

impl From<DbError> for ConsolidationError {
    fn from(error: DbError) -> Self {
        Self::Db(error)
    }
}

impl From<RowError> for ConsolidationError {
    fn from(error: RowError) -> Self {
        match error {
            RowError::Json(error) => Self::Js(error),
            RowError::NullValue => Self::Type(error.to_string()),
        }
    }
}

impl From<JsError> for ConsolidationError {
    fn from(error: JsError) -> Self {
        Self::Js(error)
    }
}

/// What a summarizing model returned.
#[derive(Clone, Debug, PartialEq)]
pub struct SummarizeResult {
    pub summary: JsString,
    pub cost: f64,
    pub model: String,
}

pub type SummarizeFn =
    Rc<dyn Fn(Vec<JsString>) -> LocalFuture<'static, Result<SummarizeResult, AppError>>>;

pub trait ConsolidationEmitter {
    fn emit(&self, event: &str, payload: Object);
}

pub trait ConsolidationLogger {
    fn log(&self, level: Level, message: &str, meta: Object);
}

/// The TF-IDF index of the memory: every entry that leaves or joins the map is mirrored in it.
pub trait TextIndexContract {
    fn add_document(&self, terms: &[String]);
    fn remove_document(&self, terms: &[String]);
}

impl TextIndexContract for RefCell<TextIndex> {
    fn add_document(&self, terms: &[String]) {
        self.borrow_mut().add_document(terms);
    }

    fn remove_document(&self, terms: &[String]) {
        self.borrow_mut().remove_document(terms);
    }
}

pub struct ConsolidationEngineOptions {
    pub db: Db,
    pub sqlite_db: Handle,
    pub entries: SharedEntries,
    pub hnsw_store: Rc<dyn MemoryVectorStore>,
    pub hnsw_write_mutex: Option<Rc<HnswWriteMutex>>,
    pub text_index: Option<Rc<dyn TextIndexContract>>,
    pub config: ConsolidationConfig,
    pub generate_embedding: EmbeddingFn,
    pub summarize_with_llm: SummarizeFn,
    pub event_emitter: Rc<dyn ConsolidationEmitter>,
    pub logger: Rc<dyn ConsolidationLogger>,
    pub exempt_domains: Vec<String>,
}

pub struct MemoryConsolidationEngine {
    db: Db,
    handle: Handle,
    entries: SharedEntries,
    hnsw: Rc<dyn MemoryVectorStore>,
    hnsw_mutex: Option<Rc<HnswWriteMutex>>,
    text_index: Option<Rc<dyn TextIndexContract>>,
    config: ConsolidationConfig,
    generate_embedding: EmbeddingFn,
    summarize_with_llm: SummarizeFn,
    emitter: Rc<dyn ConsolidationEmitter>,
    logger: Rc<dyn ConsolidationLogger>,
    exempt_domains: HashSet<String>,
}

impl MemoryConsolidationEngine {
    /// Prepares the schema and fails the rows a crash left 'pending'.
    pub fn new(options: ConsolidationEngineOptions) -> Result<Rc<Self>, ConsolidationError> {
        // Instincts are always exempt.
        let exempt_domains = std::iter::once("instinct".to_owned())
            .chain(options.exempt_domains)
            .collect();
        let engine = MemoryConsolidationEngine {
            db: options.db,
            handle: options.sqlite_db,
            entries: options.entries,
            hnsw: options.hnsw_store,
            hnsw_mutex: options.hnsw_write_mutex,
            text_index: options.text_index,
            config: options.config,
            generate_embedding: options.generate_embedding,
            summarize_with_llm: options.summarize_with_llm,
            emitter: options.event_emitter,
            logger: options.logger,
            exempt_domains,
        };
        if engine.text_index.is_none() {
            engine.logger.log(
                Level::Warn,
                "[Consolidation] No TF-IDF index supplied — every cycle will drift df/docCount and skew retrieveTFIDF scores until the next restart",
                Object::new(),
            );
        }
        engine.ensure_schema()?;
        engine.mark_stale_pending_failed(None);
        Ok(Rc::new(engine))
    }

    fn run(&self, sql: &'static str, params: Vec<Value>) -> Result<(), ConsolidationError> {
        self.db.with(&self.handle, move |c| {
            sb_sqlite::run(c, sql, &params).map(drop)
        })?;
        Ok(())
    }

    fn get(&self, sql: &'static str, param: Value) -> Result<Option<Object>, ConsolidationError> {
        Ok(self
            .db
            .with(&self.handle, move |c| sb_sqlite::get(c, sql, &[param]))?)
    }
}
