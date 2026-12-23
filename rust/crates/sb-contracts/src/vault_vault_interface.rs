//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct IVaultSyncResultItem {
    pub changed: f64,
    pub failed: f64,
    pub duration_ms: f64,
}

#[derive(Clone)]
pub struct IVaultOnUpdateListenerP0 {
    pub vault_id: String,
    pub changed_paths: Vec<String>,
}

#[derive(Clone)]
pub struct IVaultListBacklinksResultItem {
    pub wikilinks: Vec<crate::vault_vault_interface::VaultWikilink>,
    pub callers: Vec<crate::vault_vault_interface::VaultEdge>,
}

#[async_trait::async_trait(?Send)]
pub trait IVault {
    fn id(&self) -> String;
    fn kind(&self) -> crate::vault_vault_interface::VaultKind;
    fn root_path(&self) -> String;
    async fn init(&self) -> Result<(), crate::AppError>;
    async fn sync(
        &self,
    ) -> Result<crate::vault_vault_interface::IVaultSyncResultItem, crate::AppError>;
    async fn rebuild(&self) -> Result<(), crate::AppError>;
    async fn query(
        &self,
        q: crate::vault_vault_interface::VaultQuery,
    ) -> Result<crate::vault_vault_interface::VaultQueryResult, crate::AppError>;
    async fn stats(&self) -> Result<crate::vault_vault_interface::VaultStats, crate::AppError>;
    async fn dispose(&self) -> Result<(), crate::AppError>;
    fn list_files(&self) -> Result<Vec<crate::vault_vault_interface::VaultFile>, crate::AppError>;
    async fn read_file(&self, path: String) -> Result<String, crate::AppError>;
    async fn write_file(
        &self,
        path: String,
        content: String,
    ) -> Result<Option<()>, crate::AppError>;
    fn on_update(
        &self,
        listener: std::rc::Rc<dyn Fn(crate::vault_vault_interface::IVaultOnUpdateListenerP0)>,
    ) -> Result<std::rc::Rc<dyn Fn()>, crate::AppError>;
    fn retrieval_is_semantic(&self) -> Result<Option<bool>, crate::AppError>;
    async fn find_callers(
        &self,
        symbol_id: String,
    ) -> Result<Option<Vec<crate::vault_vault_interface::VaultEdge>>, crate::AppError>;
    async fn find_symbols_by_name(
        &self,
        name: String,
        limit: Option<f64>,
    ) -> Result<Option<Vec<crate::vault_vault_interface::VaultSymbol>>, crate::AppError>;
    async fn list_backlinks(
        &self,
        path: String,
    ) -> Result<Option<crate::vault_vault_interface::IVaultListBacklinksResultItem>, crate::AppError>;
    async fn read_canvas(&self) -> Result<Option<sb_js::json::Value>, crate::AppError>;
    async fn regenerate_canvas(&self) -> Result<Option<()>, crate::AppError>;
}

#[derive(Clone)]
pub enum VaultKind {
    Framework,
    UnityProject,
    Self_,
    Obsidian,
    Knowledge,
}

#[derive(Clone)]
pub enum VaultQueryLangFilterItem {
    Unknown,
    Csharp,
    Typescript,
    Markdown,
    Json,
    Hlsl,
}

#[derive(Clone)]
pub struct VaultQuery {
    pub text: String,
    pub top_k: Option<f64>,
    pub lang_filter: Option<Vec<crate::vault_vault_interface::VaultQueryLangFilterItem>>,
    pub path_glob: Option<String>,
    pub budget_tokens: Option<f64>,
    pub focus_files: Option<Vec<String>>,
}

#[derive(Clone)]
pub struct VaultQueryResult {
    pub hits: Vec<crate::vault_vault_interface::VaultHit>,
    pub budget_used: f64,
    pub truncated: bool,
}

#[derive(Clone)]
pub struct VaultStats {
    pub file_count: f64,
    pub symbol_count: f64,
    pub chunk_count: f64,
    pub last_indexed_at: Option<f64>,
    pub db_bytes: f64,
}

#[derive(Clone)]
pub enum VaultFileLang {
    Unknown,
    Csharp,
    Typescript,
    Markdown,
    Json,
    Hlsl,
}

#[derive(Clone)]
pub enum VaultFileKind {
    Source,
    Test,
    Doc,
    Config,
}

#[derive(Clone)]
pub struct VaultFile {
    pub path: String,
    pub blob_hash: String,
    pub mtime_ms: f64,
    pub size: f64,
    pub lang: crate::vault_vault_interface::VaultFileLang,
    pub kind: crate::vault_vault_interface::VaultFileKind,
    pub indexed_at: f64,
}

#[derive(Clone)]
pub enum VaultEdgeResolved {
    Exact,
    Heuristic,
}

#[derive(Clone)]
pub struct VaultEdge {
    pub from_symbol: String,
    pub to_symbol: String,
    pub kind: crate::vault_vault_interface::EdgeKind,
    pub at_line: f64,
    pub resolved: Option<crate::vault_vault_interface::VaultEdgeResolved>,
}

#[derive(Clone)]
pub struct VaultSymbol {
    pub symbol_id: String,
    pub path: String,
    pub kind: crate::vault_vault_interface::SymbolKind,
    pub name: String,
    pub display: String,
    pub start_line: f64,
    pub end_line: f64,
    pub doc: Option<String>,
}

#[derive(Clone)]
pub struct VaultWikilink {
    pub from_note: String,
    pub target: String,
    pub resolved: bool,
    pub original_target: Option<String>,
}

#[derive(Clone)]
pub struct VaultHitScores {
    pub fts: Option<f64>,
    pub hnsw: Option<f64>,
    pub rrf: f64,
}

#[derive(Clone)]
pub struct VaultHit {
    pub chunk: crate::vault_vault_interface::VaultChunk,
    pub scores: crate::vault_vault_interface::VaultHitScores,
}

#[derive(Clone)]
pub enum EdgeKind {
    Inherits,
    Implements,
    Calls,
    References,
    Imports,
    Embeds,
}

#[derive(Clone)]
pub enum SymbolKind {
    Function,
    Class,
    Method,
    Field,
    Namespace,
    Interface,
    Note,
}

#[derive(Clone)]
pub struct VaultChunk {
    pub chunk_id: String,
    pub path: String,
    pub start_line: f64,
    pub end_line: f64,
    pub content: String,
    pub token_count: f64,
}
