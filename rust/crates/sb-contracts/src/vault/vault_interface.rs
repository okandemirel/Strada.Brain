//! `vault/vault.interface.ts`.

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::Value;

use crate::open_union::open_union;
use crate::str_union::str_union;
use crate::{AppError, LocalFuture};

pub type VaultId = String;

str_union!(VaultKind {
    Framework = "framework",
    UnityProject = "unity-project",
    Self_ = "self",
    Obsidian = "obsidian",
    Knowledge = "knowledge",
});

open_union!(VaultFileLang {
    Csharp = "csharp",
    Typescript = "typescript",
    Markdown = "markdown",
    Json = "json",
    Hlsl = "hlsl",
    Unknown = "unknown",
});

open_union!(VaultFileKind {
    Source = "source",
    Test = "test",
    Doc = "doc",
    Config = "config",
});

#[derive(Clone, Debug, PartialEq)]
pub struct VaultFile {
    pub path: String,
    pub blob_hash: String,
    pub mtime_ms: f64,
    pub size: f64,
    pub lang: VaultFileLang,
    pub kind: VaultFileKind,
    pub indexed_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultChunk {
    pub chunk_id: String,
    pub path: String,
    pub start_line: f64,
    pub end_line: f64,
    pub content: JsString,
    pub token_count: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultHitScores {
    pub fts: Option<f64>,
    pub hnsw: Option<f64>,
    pub rrf: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultHit {
    pub chunk: VaultChunk,
    pub scores: VaultHitScores,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VaultQuery {
    pub text: JsString,
    pub top_k: Option<f64>,
    pub lang_filter: Option<Vec<VaultFileLang>>,
    pub path_glob: Option<JsString>,
    pub budget_tokens: Option<f64>,
    /// Vault-relative paths whose symbols seed the re-ranking.
    pub focus_files: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultQueryResult {
    pub hits: Vec<VaultHit>,
    pub budget_used: f64,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultStats {
    pub file_count: f64,
    pub symbol_count: f64,
    pub chunk_count: f64,
    pub last_indexed_at: Option<f64>,
    pub db_bytes: f64,
}

open_union!(EdgeKind {
    Calls = "calls",
    References = "references",
    Inherits = "inherits",
    Implements = "implements",
    Imports = "imports",
    Embeds = "embeds",
});

open_union!(SymbolKind {
    Class = "class",
    Method = "method",
    Field = "field",
    Namespace = "namespace",
    Function = "function",
    Interface = "interface",
    Note = "note",
});

#[derive(Clone, Debug, PartialEq)]
pub struct VaultSymbol {
    pub symbol_id: String,
    pub path: String,
    pub kind: SymbolKind,
    pub name: String,
    pub display: String,
    pub start_line: f64,
    pub end_line: f64,
    pub doc: Option<JsString>,
}

open_union!(
    /// How the target was bound: the extractor's own id, or a name only one symbol has.
    VaultEdgeResolved {
        Exact = "exact",
        Heuristic = "heuristic",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct VaultEdge {
    pub from_symbol: String,
    pub to_symbol: String,
    pub kind: EdgeKind,
    pub at_line: f64,
    /// Absent: unresolved.
    pub resolved: Option<VaultEdgeResolved>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultWikilink {
    pub from_note: String,
    pub target: String,
    pub resolved: bool,
    /// The authored token, where `target` was rewritten. The outer `None` is an absent member,
    /// the inner one `null`.
    pub original_target: Option<Option<String>>,
}

/// What `sync` did. `failed` counts paths it could not bring current.
#[derive(Clone, Debug, PartialEq)]
pub struct VaultSyncResult {
    pub changed: f64,
    pub failed: f64,
    pub duration_ms: f64,
    /// `canvas?`: absent unless a vault that reports it (Obsidian) tried to regenerate.
    pub canvas: Option<VaultCanvasStatus>,
}

/// `{ ok: boolean; error?: string }`.
#[derive(Clone, Debug, PartialEq)]
pub struct VaultCanvasStatus {
    pub ok: bool,
    pub error: Option<String>,
}

/// A note write the Obsidian API took. With `reindexed` false the note changed but search still
/// serves its previous rows until the next sync.
#[derive(Clone, Debug, PartialEq)]
pub struct VaultNoteWriteResult {
    pub reindexed: bool,
    pub reindex_error: Option<String>,
}

/// The note writer the learning pipeline is given. Never fails: implementations log and answer
/// whether the note was written.
pub trait DevKnowledgeNoteWriter {
    fn write_note<'a>(&'a self, rel_path: &'a str, content: &'a JsString) -> LocalFuture<'a, bool>;
}

/// What an update listener is told.
#[derive(Clone, Debug, PartialEq)]
pub struct VaultUpdate {
    pub vault_id: VaultId,
    pub changed_paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultBacklinks {
    pub wikilinks: Vec<VaultWikilink>,
    pub callers: Vec<VaultEdge>,
}

/// A method the source marks optional gives `None` when the vault has none.
#[async_trait::async_trait(?Send)]
pub trait IVault {
    fn id(&self) -> VaultId;

    fn kind(&self) -> VaultKind;

    fn root_path(&self) -> String;

    async fn init(&self) -> Result<(), AppError>;

    async fn sync(&self) -> Result<VaultSyncResult, AppError>;

    async fn query(&self, q: VaultQuery) -> Result<VaultQueryResult, AppError>;

    async fn stats(&self) -> Result<VaultStats, AppError>;

    async fn dispose(&self) -> Result<(), AppError>;

    fn list_files(&self) -> Result<Vec<VaultFile>, AppError>;

    async fn read_file(&self, path: &str) -> Result<String, AppError>;

    /// `reindexFile?()`, which the interface does not declare and a vault may have.
    fn reindex_file(&self, path: String) -> Option<LocalFuture<'static, Result<bool, AppError>>> {
        let _ = path;
        None
    }

    /// `writeFile?()`.
    fn write_file<'a>(
        &'a self,
        path: &'a str,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        let _ = (path, content);
        None
    }

    /// Gives the function that removes the listener.
    fn on_update(&self, listener: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError>;

    /// `retrievalIsSemantic?()`: whether the vault answers with vectors too.
    fn retrieval_is_semantic(&self) -> Option<Result<bool, AppError>> {
        None
    }

    /// `findCallers?()`.
    fn find_callers<'a>(
        &'a self,
        symbol_id: &'a str,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultEdge>, AppError>>> {
        let _ = symbol_id;
        None
    }

    /// `findSymbolsByName?()`.
    fn find_symbols_by_name<'a>(
        &'a self,
        name: &'a str,
        limit: Option<f64>,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultSymbol>, AppError>>> {
        let _ = (name, limit);
        None
    }

    /// `listBacklinks?()`: wikilinks to the path and code callers of its symbols.
    fn list_backlinks<'a>(
        &'a self,
        path: &'a str,
    ) -> Option<LocalFuture<'a, Result<VaultBacklinks, AppError>>> {
        let _ = path;
        None
    }

    /// `readCanvas?()`.
    fn read_canvas(&self) -> Option<LocalFuture<'_, Result<Value, AppError>>> {
        None
    }

    /// `regenerateCanvas?()`.
    fn regenerate_canvas(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        None
    }

    /// `reindexFile?()`: what the vault tools and the write hook look for.
    fn reindex_file<'a>(
        &'a self,
        path: &'a str,
    ) -> Option<LocalFuture<'a, Result<bool, AppError>>> {
        let _ = path;
        None
    }

    /// `startWatch?()`; `None` as the argument is the vault's default debounce.
    fn start_watch(
        &self,
        debounce_ms: Option<f64>,
    ) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        let _ = debounce_ms;
        None
    }

    /// `appendNote?()`, of an Obsidian vault.
    fn append_note<'a>(
        &'a self,
        path: &'a str,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<VaultNoteWriteResult, AppError>>> {
        let _ = (path, content);
        None
    }

    /// `appendToHeading?()`, of an Obsidian vault.
    fn append_to_heading<'a>(
        &'a self,
        path: &'a str,
        heading: &'a JsString,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<VaultNoteWriteResult, AppError>>> {
        let _ = (path, heading, content);
        None
    }

    /// `searchObsidian?()`: the API's answer as it came.
    fn search_obsidian<'a>(
        &'a self,
        query: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<Value, AppError>>> {
        let _ = query;
        None
    }
}
