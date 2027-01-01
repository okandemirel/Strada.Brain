//! The recorded world of `fixtures/sb-tools/W6-TOOL1/world.ts`: a project folder, one call of
//! one tool with mocked collaborators, and what it answered, asked of them and left on disk.

// Test code may unwrap, and not every test file uses every helper.
#![allow(clippy::unwrap_used, clippy::unimplemented, dead_code)]

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, IChannelInteractive};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::entry::*;
use sb_contracts::memory::manager::*;
use sb_contracts::memory::query::*;
use sb_contracts::rag::rag_interface::IRAGPipeline;
use sb_contracts::rag::traits::*;
use sb_contracts::rag::types::*;
use sb_contracts::traits::VaultDirectory;
use sb_contracts::vault::vault_interface::*;
use sb_contracts::vault::vault_registry::VaultInitState;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_js::{JsString, path};
use sb_tools::agents::tools::*;
use sb_workspace::agents::multi::lease_code_index::{
    PublishedCodeIndex, register_checkout_code_index,
};

/// The time every file of a world carries, in seconds.
const MTIME: u64 = 1_700_000_000;

pub type Log = Rc<RefCell<Vec<Value>>>;

pub fn text(s: impl AsRef<str>) -> Value {
    Value::String(JsString::from(s.as_ref()))
}

pub fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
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

fn optional<T>(value: Option<T>, encode: impl FnOnce(T) -> Value) -> Value {
    value.map_or(Value::Undefined, encode)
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

pub fn get_num(value: &Value, name: &str) -> Option<f64> {
    match get(value, name) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

pub fn get_bool(value: &Value, name: &str) -> bool {
    matches!(get(value, name), Some(Value::Bool(true)))
}

pub fn items<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    match get(value, name) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// `$T` is the project, `$B` the folder it lies in.
#[derive(Clone)]
pub struct Places {
    pub root: String,
    pub base: String,
}

impl Places {
    /// The drive of the project on Windows, as `record.ts` has it.
    pub fn drive(&self) -> String {
        match self.root.chars().next() {
            Some(first) if cfg!(windows) => format!("{first}:"),
            _ => "C:".to_owned(),
        }
    }

    fn here(&self, s: &str) -> String {
        s.replace("$V:", &self.drive())
            .replace("$T", &self.root)
            .replace("$B", &self.base)
    }

    pub fn unmask(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => Value::String(match s.to_utf8() {
                Some(s) => JsString::from(self.here(&s).as_str()),
                None => s.clone(),
            }),
            Value::Array(all) => array(all.iter().map(|v| self.unmask(v)).collect()),
            Value::Object(all) => {
                if let Some(Value::Array(repeat)) = all.get("$repeat")
                    && let [Value::String(s), Value::Number(n)] = repeat.as_slice()
                {
                    return text(s.to_string_lossy().repeat(*n as usize));
                }
                let mut out = Object::new();
                for (k, v) in all.iter() {
                    out.insert(k.clone(), self.unmask(v));
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }

    pub fn mask(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => Value::String(match s.to_utf8() {
                Some(s) => {
                    let drive = self.drive();
                    JsString::from(
                        s.replace(&self.root, "$T")
                            .replace(&self.base, "$B")
                            .replace(&format!("{drive}Docs"), "$V:Docs")
                            .replace(&format!("{drive}sub"), "$V:sub")
                            .as_str(),
                    )
                }
                None => s.clone(),
            }),
            Value::Array(all) => array(all.iter().map(|v| self.mask(v)).collect()),
            Value::Object(all) => {
                let mut out = Object::new();
                for (k, v) in all.iter() {
                    if !matches!(v, Value::Undefined) {
                        out.insert(k.clone(), self.mask(v));
                    }
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.as_bytes().chunks(2).count())
        .map(|i| u8::from_str_radix(s.get(2 * i..2 * i + 2).unwrap(), 16).unwrap())
        .collect()
}

pub fn set_time(file: &Path) {
    let at = UNIX_EPOCH + Duration::from_secs(MTIME);
    let handle = fs::File::options()
        .write(true)
        .open(path::named(file))
        .unwrap();
    handle
        .set_times(fs::FileTimes::new().set_accessed(at).set_modified(at))
        .unwrap();
}

fn build(places: &Places, entries: &[Value]) {
    for entry in entries {
        let at = path::join(&[&places.root, &get_str(entry, "path").unwrap()]);
        fs::create_dir_all(path::named(&path::dirname(&at))).unwrap();
        if get_bool(entry, "dir") {
            fs::create_dir_all(path::named(&at)).unwrap();
        } else if let Some(link) = get_str(entry, "link") {
            sb_log::node_fs::symlink(&places.here(&link), &at).unwrap();
        } else {
            let body = match get_str(entry, "hex") {
                Some(hex) => unhex(&hex),
                None => get_str(entry, "text")
                    .unwrap_or_default()
                    .repeat(get_num(entry, "repeat").unwrap_or(1.0) as usize)
                    .into_bytes(),
            };
            fs::write(path::named(&at), body).unwrap();
            set_time(Path::new(&at));
        }
    }
}

/// Every path under `dir`, in code-unit order, with what a file holds.
fn tree(root: &str, under: &str, out: &mut Vec<Value>) {
    let mut names: Vec<String> = fs::read_dir(path::named(&path::join(&[root, under])))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    for name in names {
        let rel = if under.is_empty() {
            name
        } else {
            format!("{under}/{name}")
        };
        let at = path::join(&[root, &rel]);
        let meta = fs::symlink_metadata(path::named(&at)).unwrap();
        if meta.file_type().is_symlink() {
            out.push(array(vec![text(&rel), text("link")]));
        } else if meta.is_dir() {
            out.push(array(vec![text(&rel), text("dir")]));
            tree(root, &rel, out);
        } else {
            let bytes = fs::read(path::named(&at)).unwrap();
            let body = match std::str::from_utf8(&bytes) {
                Ok(s) => s.to_owned(),
                Err(_) => format!(
                    "hex:{}",
                    bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
                ),
            };
            let body = if sb_js::len16(&body) > 2000 {
                #[allow(clippy::disallowed_methods)] // Bytes.
                let length = bytes.len();
                format!("length:{length}")
            } else {
                mask_guids(&body)
            };
            out.push(array(vec![text(&rel), text(&body)]));
        }
    }
}

fn mask_guids(body: &str) -> String {
    let mut parts = body.split("guid: ");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str("guid: ");
        match part.get(..32) {
            Some(head)
                if head
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) =>
            {
                out.push_str("$GUID");
                out.push_str(part.get(32..).unwrap_or_default());
            }
            _ => out.push_str(part),
        }
    }
    out
}

// ── Collaborators ──────────────────────────────────────────────────────────────

struct Chat {
    answer: String,
    log: Log,
}

impl Channel for Chat {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Chat {
    async fn request_confirmation(&self, r: ConfirmationRequest) -> Result<JsString, AppError> {
        let request = object(vec![
            ("chatId", text(&r.chat_id)),
            ("userId", optional(r.user_id, text)),
            ("question", Value::String(r.question)),
            (
                "options",
                array(r.options.into_iter().map(Value::String).collect()),
            ),
            ("details", optional(r.details, Value::String)),
        ]);
        self.log
            .borrow_mut()
            .push(array(vec![text("requestConfirmation"), request]));
        Ok(JsString::from(self.answer.as_str()))
    }
}

fn error(message: &str) -> AppError {
    AppError::new(message)
}

struct Rag {
    given: Value,
    log: Log,
}

impl Rag {
    fn answer<T>(&self, call: Vec<Value>, value: T) -> Result<T, AppError> {
        self.log.borrow_mut().push(array(call));
        match get_str(&self.given, "fail") {
            Some(message) => Err(error(&message)),
            None => Ok(value),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Rag {
    async fn initialize(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn index_file(&self, file_path: &str, content: &str) -> Result<f64, AppError> {
        let call = vec![text("indexFile"), text(file_path), text(content)];
        self.answer(call, get_num(&self.given, "indexed").unwrap_or(0.0))
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn index_project(
        &self,
        project_path: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        let stats = get(&self.given, "stats").cloned().unwrap_or(Value::Null);
        let n = |name| get_num(&stats, name);
        let stats = IndexingStats {
            total_files: n("totalFiles").unwrap_or(0.0),
            total_chunks: n("totalChunks").unwrap_or(0.0),
            indexed_at: 0.0,
            duration_ms: n("durationMs").unwrap_or(0.0),
            changed_files: n("changedFiles").unwrap_or(0.0),
            errors: Vec::new(),
        };
        self.answer(vec![text("indexProject"), text(project_path)], stats)
    }
    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let o = options.unwrap_or_default();
        let options = object(vec![
            ("topK", optional(o.top_k, Value::Number)),
            (
                "kinds",
                optional(o.kinds, |kinds| {
                    array(kinds.iter().map(|k| text(k.as_str())).collect())
                }),
            ),
            ("filePattern", optional(o.file_pattern, Value::String)),
            ("filePatternRoot", optional(o.file_pattern_root, text)),
        ]);
        let results = items(&self.given, "results")
            .iter()
            .map(|r| SearchResult {
                chunk: sb_retrieval::rag::chunk_json::chunk_from_value(get(r, "chunk").unwrap()),
                vector_score: get_num(r, "vectorScore").unwrap_or(0.0),
                rerank_score: None,
                final_score: get_num(r, "finalScore").unwrap_or(0.0),
                matched_keywords: None,
                match_explanation: None,
            })
            .collect();
        self.answer(
            vec![text("search"), Value::String(query.clone()), options],
            results,
        )
    }
    fn format_context(
        &self,
        _: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        unimplemented!()
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        unimplemented!()
    }
}

struct Memory {
    given: Value,
    log: Log,
}

fn entry(value: &Value) -> MemoryEntry {
    let tags = items(value, "tags")
        .iter()
        .filter_map(|t| match t {
            Value::String(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    let body = match get_str(value, "type").as_deref() {
        Some("note") => MemoryEntryBody::Note(NoteFields {
            kind: NoteKind::Note,
            title: None,
            source: JsString::from(""),
        }),
        Some("conversation") => MemoryEntryBody::Conversation(ConversationFields {
            user_message: JsString::from(""),
            assistant_message: None,
            turn_number: None,
        }),
        other => MemoryEntryBody::Other(other.map(str::to_owned)),
    };
    MemoryEntry {
        base: MemoryEntryBase {
            id: get_str(value, "id").unwrap_or_default(),
            content: get_str(value, "content")
                .map(|s| JsString::from(s.as_str()))
                .unwrap_or_default(),
            created_at: get_num(value, "createdAt").unwrap_or(0.0),
            last_accessed_at: None,
            access_count: 0.0,
            tags,
            importance: MemoryImportance::Medium,
            archived: false,
            embedding: None,
            metadata: Object::new(),
            chat_id: get_str(value, "chatId"),
            user_id: None,
            project_id: None,
            shared: None,
            unified: None,
            read_from: Object::new(),
        },
        body,
    }
}

#[async_trait::async_trait(?Send)]
impl IMemoryManager for Memory {
    async fn retrieve(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        let (mode, query) = match options.mode {
            RetrievalMode::Text(mode) => ("text", mode.query),
            _ => unimplemented!(),
        };
        let base = options.base;
        let scope = optional(base.scope, |s| {
            object(vec![
                ("chatId", optional(s.chat_id, text)),
                ("userId", optional(s.user_id, text)),
            ])
        });
        let asked = object(vec![
            ("mode", text(mode)),
            ("query", Value::String(query)),
            ("limit", optional(base.limit, Value::Number)),
            ("minScore", optional(base.min_score, Value::Number)),
            ("scope", scope),
            (
                "types",
                optional(base.types, |types| {
                    array(types.iter().map(|t| text(t.as_str())).collect())
                }),
            ),
        ]);
        self.log
            .borrow_mut()
            .push(array(vec![text("retrieve"), asked]));
        if let Some(message) = get_str(&self.given, "fail") {
            return Err(error(&message));
        }
        if let Some(message) = get_str(&self.given, "err") {
            return Ok(MemoryResult::Err(error(&message)));
        }
        Ok(MemoryResult::Ok(
            items(&self.given, "results")
                .iter()
                .map(|r| RetrievalResult {
                    entry: entry(get(r, "entry").unwrap()),
                    score: get_num(r, "score").unwrap(),
                    match_reason: None,
                    matched_terms: None,
                })
                .collect(),
        ))
    }

    fn get_stats(&self) -> Result<MemoryStats, AppError> {
        self.log.borrow_mut().push(array(vec![text("getStats")]));
        let stats = get(&self.given, "stats").cloned().unwrap_or(Value::Null);
        let n = |name| get_num(&stats, name).unwrap_or(0.0);
        Ok(MemoryStats {
            total_entries: n("totalEntries"),
            entries_by_type: Object::new(),
            entries_by_importance: Object::new(),
            conversation_count: n("conversationCount"),
            note_count: n("noteCount"),
            error_count: 0.0,
            archived_count: 0.0,
            has_analysis_cache: false,
            storage_size_bytes: 0.0,
            last_compacted_at: None,
            average_query_time_ms: 0.0,
        })
    }

    async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn cache_analysis(
        &self,
        _: StradaProjectAnalysis,
        _: &str,
        _: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn get_cached_analysis(
        &self,
        _: &str,
        _: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        unimplemented!()
    }
    async fn invalidate_analysis(&self, _: &str) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn store_conversation(
        &self,
        _: &str,
        _: &JsString,
        _: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn get_chat_history(
        &self,
        _: &str,
        _: Option<ChatHistoryOptions>,
    ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError> {
        unimplemented!()
    }
    async fn store_note(
        &self,
        _: &JsString,
        _: Option<StoreNoteOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn store_error(
        &self,
        _: &AppError,
        _: StoreErrorContext,
        _: Option<StoreErrorOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn resolve_error(&self, _: &str, _: &JsString) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn store_entry(&self, _: NewMemoryEntry) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!()
    }
    async fn get_entry(&self, _: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError> {
        unimplemented!()
    }
    async fn update_entry(
        &self,
        _: &str,
        _: Object,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!()
    }
    async fn delete_entry(&self, _: &str) -> Result<MemoryResult<bool>, AppError> {
        unimplemented!()
    }
    async fn retrieve_paginated(
        &self,
        _: RetrievalOptions,
        _: Pagination,
    ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError> {
        unimplemented!()
    }
    async fn retrieve_semantic(
        &self,
        _: &JsString,
        _: Option<SemanticSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        unimplemented!()
    }
    async fn retrieve_from_chat(
        &self,
        _: &str,
        _: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
        unimplemented!()
    }
    async fn archive_old_entries(&self, _: f64) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!()
    }
    async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError> {
        unimplemented!()
    }
    fn get_health(&self) -> Result<MemoryHealth, AppError> {
        unimplemented!()
    }
    async fn export(&self, _: Option<ExportOptions>) -> Result<MemoryResult<Object>, AppError> {
        unimplemented!()
    }
    async fn import(&self, _: Object) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!()
    }
}

struct Index(Log);

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for Index {
    async fn index_file(&self, file_path: &str, content: &str) -> Result<(), AppError> {
        let call = vec![text("indexFile"), text(file_path), text(content)];
        self.0.borrow_mut().push(array(call));
        Ok(())
    }
    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        let call = vec![text("removeFile"), text(file_path)];
        self.0.borrow_mut().push(array(call));
        Ok(())
    }
}

struct Registered(Box<dyn Fn()>);

impl Drop for Registered {
    fn drop(&mut self) {
        (self.0)();
    }
}

struct Vault {
    given: Value,
    root: String,
    log: Log,
}

impl Vault {
    fn note(&self, call: Vec<Value>) {
        self.log.borrow_mut().push(array(call));
    }
}

#[async_trait::async_trait(?Send)]
impl IVault for Vault {
    fn id(&self) -> VaultId {
        VaultId::from("vault-1")
    }
    fn kind(&self) -> VaultKind {
        VaultKind::UnityProject
    }
    fn root_path(&self) -> String {
        self.root.clone()
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        self.note(vec![text("listFiles")]);
        Ok(items(&self.given, "files")
            .iter()
            .map(|f| VaultFile {
                path: get_str(f, "path").unwrap(),
                blob_hash: String::new(),
                mtime_ms: get_num(f, "mtimeMs").unwrap(),
                size: get_num(f, "size").unwrap(),
                lang: VaultFileLang::Unknown,
                kind: VaultFileKind::Source,
                indexed_at: 0.0,
            })
            .collect())
    }
    async fn read_file(&self, path: &str) -> Result<String, AppError> {
        self.note(vec![text("readFile"), text(path)]);
        get_str(&self.given, "content").ok_or_else(|| error("no content"))
    }
    fn reindex_file(&self, path: String) -> Option<LocalFuture<'static, Result<bool, AppError>>> {
        let reindex = get(&self.given, "reindex")?.clone();
        self.note(vec![text("reindexFile"), text(&path)]);
        Some(Box::pin(std::future::ready(match &reindex {
            Value::String(message) => Err(error(&message.to_string_lossy())),
            _ => Ok(true),
        })))
    }
    fn find_symbols_by_name<'a>(
        &'a self,
        name: &'a str,
        limit: Option<f64>,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultSymbol>, AppError>>> {
        let symbols = get(&self.given, "symbols")?.clone();
        self.note(vec![
            text("findSymbolsByName"),
            text(name),
            optional(limit, Value::Number),
        ]);
        Some(Box::pin(std::future::ready(match &symbols {
            Value::Array(all) => Ok(all
                .iter()
                .map(|s| VaultSymbol {
                    symbol_id: String::new(),
                    path: get_str(s, "path").unwrap(),
                    kind: SymbolKind::Class,
                    name: String::new(),
                    display: String::new(),
                    start_line: get_num(s, "startLine").unwrap(),
                    end_line: get_num(s, "endLine").unwrap(),
                    doc: None,
                })
                .collect()),
            _ => Err(error("no symbols")),
        })))
    }

    async fn init(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        unimplemented!()
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        unimplemented!()
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        unimplemented!()
    }
    async fn dispose(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        unimplemented!()
    }
}

struct Registry {
    vault: Rc<Vault>,
    log: Log,
}

impl VaultDirectory for Registry {
    fn get_init_state(&self, _: String) -> Result<Option<VaultInitState>, AppError> {
        unimplemented!()
    }
    fn resolve(&self, _: String) -> Result<Option<Rc<dyn IVault>>, AppError> {
        unimplemented!()
    }
    fn ids(&self) -> Result<Vec<String>, AppError> {
        unimplemented!()
    }
    fn list(&self) -> Result<Vec<Rc<dyn IVault>>, AppError> {
        unimplemented!()
    }
    fn resolve_vault_for_path(
        &self,
        file: String,
        cwd: Option<String>,
    ) -> Result<Option<Rc<dyn IVault>>, AppError> {
        self.log.borrow_mut().push(array(vec![
            text("resolveVaultForPath"),
            text(file),
            optional(cwd, text),
        ]));
        Ok(Some(Rc::clone(&self.vault) as Rc<dyn IVault>))
    }
}

pub fn tool_for(name: &str, mocks: &Value, log: &Log) -> Box<dyn ITool> {
    let rag = || {
        Rc::new(Rag {
            given: get(mocks, "rag").cloned().unwrap_or(Value::Null),
            log: Rc::clone(log),
        })
    };
    match name {
        "ask_user" => Box::new(ask_user::AskUserTool),
        "show_plan" => Box::new(show_plan::ShowPlanTool),
        "code_quality" => Box::new(code_quality::CodeQualityTool),
        "glob_search" => Box::new(search::GlobSearchTool),
        "grep_search" => Box::new(search::GrepSearchTool::default()),
        "list_directory" => Box::new(search::ListDirectoryTool),
        "file_read" => Box::new(file_read::FileReadTool),
        "file_write" => Box::new(file_write::FileWriteTool),
        "file_edit" => Box::new(file_edit::FileEditTool),
        "file_delete" => Box::new(file_manage::FileDeleteTool),
        "file_rename" => Box::new(file_manage::FileRenameTool),
        "file_delete_directory" => Box::new(file_manage::FileDeleteDirectoryTool),
        "code_search" => Box::new(code_search::CodeSearchTool::new(rag())),
        "rag_index" => Box::new(rag_index::RAGIndexTool::new(rag())),
        "memory_search" => Box::new(memory_search::MemorySearchTool::new(Rc::new(Memory {
            given: get(mocks, "memory").cloned().unwrap_or(Value::Null),
            log: Rc::clone(log),
        }))),
        other => panic!("no tool {other}"),
    }
}

pub fn result_value(result: ToolExecutionResult) -> Value {
    let metadata = result.metadata.map_or(Value::Undefined, |m| {
        let mut all = Object::new();
        if let Some(ms) = m.execution_time_ms {
            all.insert("executionTimeMs", Value::Number(ms));
        }
        for (k, v) in m.extra.iter() {
            all.insert(k.clone(), v.clone());
        }
        Value::Object(all)
    });
    object(vec![
        ("content", Value::String(result.content)),
        ("isError", optional(result.is_error, Value::Bool)),
        ("metadata", metadata),
    ])
}

/// Runs one recorded scenario on the port; call it on the runtime thread.
pub async fn run(scenario: Value) -> Value {
    // The tools that log do it as in the product, where the logger is up.
    let log_file = std::env::temp_dir().join(format!("w6-{}.log", std::process::id()));
    sb_log::create_logger("error", &log_file.to_string_lossy()).unwrap();
    let temp = sb_replay::TempDir::new().unwrap();
    let base = temp.path();
    let places = Places {
        root: path::join(&[&base, "project"]),
        base,
    };
    fs::create_dir(&places.root).unwrap();
    build(&places, items(&scenario, "files"));

    let log = Log::default();
    let mocks = get(&scenario, "mocks").cloned().unwrap_or(Value::Null);
    let _registered = get_bool(&mocks, "codeIndex").then(|| {
        let index = Rc::new(Index(Rc::clone(&log)));
        Registered(register_checkout_code_index(&places.root, index))
    });
    let given = places.unmask(get(&scenario, "context").unwrap_or(&Value::Null));
    let channel = get(&mocks, "channel").map(|c| {
        Rc::new(Chat {
            answer: get_str(c, "answer").unwrap(),
            log: Rc::clone(&log),
        }) as Rc<dyn Channel>
    });
    let vault_registry = get(&mocks, "vault").map(|v| {
        let root = if get_bool(v, "outside") {
            format!("{}/elsewhere", places.base)
        } else {
            path::join(&[&places.root, &get_str(v, "root").unwrap_or_default()])
        };
        let vault = Rc::new(Vault {
            given: v.clone(),
            root,
            log: Rc::clone(&log),
        });
        Rc::new(Registry {
            vault,
            log: Rc::clone(&log),
        }) as Rc<dyn VaultDirectory>
    });
    let context = ToolContext {
        project_path: places.root.clone(),
        working_directory: places.root.clone(),
        read_only: get_bool(&given, "readOnly"),
        user_authorized_paths: get(&given, "userAuthorizedPaths").map(|_| {
            items(&given, "userAuthorizedPaths")
                .iter()
                .filter_map(|p| match p {
                    Value::String(s) => Some(s.to_string_lossy()),
                    _ => None,
                })
                .collect()
        }),
        chat_id: get_str(&given, "chatId"),
        user_id: get_str(&given, "userId"),
        recall_user_id: get_str(&given, "recallUserId"),
        channel,
        vault_registry,
        ..ToolContext::default()
    };

    let name = get_str(&scenario, "tool").unwrap();
    let tool = tool_for(&name, &mocks, &log);
    let input = match places.unmask(get(&scenario, "input").unwrap()) {
        Value::Object(ref input) => input.clone(),
        _ => Object::new(),
    };
    let outcome = tool.execute(input, context).await;
    // A detached reindex logs before the next turn.
    sb_rt::sleep(1.0).await;

    let outcome = match outcome {
        Ok(result) => ("result", result_value(result)),
        Err(e) => (
            "thrown",
            object(vec![("name", text(&e.name)), ("message", text(&e.message))]),
        ),
    };
    let mut after = Vec::new();
    tree(&places.root, "", &mut after);
    let calls = log.borrow().clone();
    places.mask(&object(vec![
        outcome,
        ("calls", array(calls)),
        ("tree", array(after)),
    ]))
}

/// What the model is told of a tool.
pub fn describe(name: &str) -> Value {
    let tool = tool_for(name, &Value::Null, &Log::default());
    object(vec![
        ("name", text(tool.name())),
        ("description", text(tool.description())),
        ("inputSchema", Value::Object(tool.input_schema())),
    ])
}
