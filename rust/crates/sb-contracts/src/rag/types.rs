//! Chunks, search results and helpers of `rag/rag.interface.ts`.
//!
//! A chunk is a [`BaseChunk`] and the fields of its shape. `Chunk` holds any shape; which kind
//! of chunk it is is read from the kind's text, as the guards do.

use sb_js::JsString;
use sb_js::json::Object;
use sb_values::common::token_estimator::estimate_text_tokens;

use crate::open_union::open_union;
use crate::rag::docs::doc_rag_interface::FrameworkDocFields;
use crate::str_union::str_union;

str_union!(CodeChunkKind {
    Class = "class",
    Struct = "struct",
    Interface = "interface",
    Enum = "enum",
    Method = "method",
    Function = "function",
    Constructor = "constructor",
    Property = "property",
    Field = "field",
    Namespace = "namespace",
    FileHeader = "file_header",
    Region = "region",
    CommentBlock = "comment_block",
    Unknown = "unknown",
});

str_union!(DocChunkKind {
    Markdown = "markdown",
    XmlDoc = "xml_doc",
    Readme = "readme",
    Changelog = "changelog",
    License = "license",
    ApiDoc = "api_doc",
});

/// All chunk kinds, and whatever other text a stored chunk has. Made by `From`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChunkKind {
    Code(CodeChunkKind),
    Doc(DocChunkKind),
    Generic,
    Other(String),
}

impl ChunkKind {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Code(kind) => kind.as_str(),
            Self::Doc(kind) => kind.as_str(),
            Self::Generic => "generic",
            Self::Other(text) => text,
        }
    }
}

impl From<&str> for ChunkKind {
    fn from(text: &str) -> Self {
        if let Some(kind) = CodeChunkKind::parse(text) {
            Self::Code(kind)
        } else if let Some(kind) = DocChunkKind::parse(text) {
            Self::Doc(kind)
        } else if text == "generic" {
            Self::Generic
        } else {
            Self::Other(text.to_owned())
        }
    }
}

impl std::fmt::Display for ChunkKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BaseChunk {
    pub id: String,
    pub content: JsString,
    pub content_hash: String,
    /// The hash of the whole file, as of the run that wrote the chunk.
    pub file_content_hash: Option<String>,
    pub file_path: String,
    pub indexed_at: f64,
    pub embedding: Option<Vec<f64>>,
    /// The object a stored chunk was read from: its member order and the members no field
    /// names. Empty for a new chunk.
    pub read_from: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChunkOf<B> {
    pub base: BaseChunk,
    pub body: B,
}

open_union!(AccessModifier {
    Public = "public",
    Private = "private",
    Protected = "protected",
    Internal = "internal",
    Static = "static",
});

#[derive(Clone, Debug, PartialEq)]
pub struct CodeFields {
    pub kind: ChunkKind,
    pub start_line: f64,
    pub end_line: f64,
    pub symbol: Option<JsString>,
    pub parent_symbol: Option<JsString>,
    pub namespace: Option<JsString>,
    pub language: String,
    pub access_modifier: Option<AccessModifier>,
    pub type_parameters: Option<Vec<JsString>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocFields {
    pub kind: ChunkKind,
    pub title: Option<JsString>,
    pub section: Option<JsString>,
    /// Such as `["ClassName", "MethodName"]`.
    pub hierarchy: Option<Vec<JsString>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GenericFields {
    pub metadata: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChunkBody {
    Code(CodeFields),
    Doc(DocFields),
    FrameworkDoc(FrameworkDocFields),
    Generic(GenericFields),
}

pub type CodeChunk = ChunkOf<CodeFields>;
pub type DocumentationChunk = ChunkOf<DocFields>;
pub type GenericChunk = ChunkOf<GenericFields>;
pub type Chunk = ChunkOf<ChunkBody>;

macro_rules! bodies {
    ($($fields:ident => $variant:ident),+) => {$(
        impl From<$fields> for ChunkBody {
            fn from(fields: $fields) -> Self {
                Self::$variant(fields)
            }
        }
    )+};
}
bodies!(
    CodeFields => Code,
    DocFields => Doc,
    FrameworkDocFields => FrameworkDoc,
    GenericFields => Generic
);

impl<B: Into<ChunkBody>> ChunkOf<B> {
    pub fn widen(self) -> Chunk {
        Chunk {
            base: self.base,
            body: self.body.into(),
        }
    }
}

impl Chunk {
    /// The `kind` member.
    pub fn kind(&self) -> ChunkKind {
        match &self.body {
            ChunkBody::Code(code) => code.kind.clone(),
            ChunkBody::Doc(doc) => doc.kind.clone(),
            ChunkBody::FrameworkDoc(framework) => framework.doc.kind.clone(),
            ChunkBody::Generic(_) => ChunkKind::Generic,
        }
    }
}

pub fn is_code_chunk(chunk: &Chunk) -> bool {
    matches!(chunk.kind(), ChunkKind::Code(_))
}

pub fn is_documentation_chunk(chunk: &Chunk) -> bool {
    matches!(chunk.kind(), ChunkKind::Doc(_))
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchResult<T = Chunk> {
    pub chunk: T,
    /// Cosine similarity.
    pub vector_score: f64,
    pub rerank_score: Option<f64>,
    pub final_score: f64,
    pub matched_keywords: Option<Vec<JsString>>,
    pub match_explanation: Option<JsString>,
}

/// What a context formatter produced: the spans it rendered, as rendered, and those the budget
/// refused.
#[derive(Clone, Debug, PartialEq)]
pub struct FormattedContext {
    pub text: JsString,
    pub included: Vec<SearchResult>,
    pub dropped: Vec<SearchResult>,
}

pub type RAGSearchResult = SearchResult;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchOptions {
    pub top_k: Option<f64>,
    pub min_score: Option<f64>,
    pub kinds: Option<Vec<ChunkKind>>,
    /// A glob over the path relative to `file_pattern_root`.
    pub file_pattern: Option<JsString>,
    /// Default: the working directory.
    pub file_pattern_root: Option<String>,
    pub language: Option<String>,
    pub use_reranking: Option<bool>,
    /// Fetch this many times `top_k` candidates for reranking.
    pub candidate_multiplier: Option<f64>,
    /// 1 is pure vector.
    pub vector_weight: Option<f64>,
    pub query_embedding: Option<Vec<f64>>,
}

str_union!(TruncationStrategy {
    DropLowest = "drop_lowest",
    TruncateContent = "truncate_content",
    None = "none",
});

#[derive(Clone, Debug, PartialEq)]
pub struct ContextBudget {
    pub max_tokens: f64,
    pub truncation_strategy: TruncationStrategy,
    pub context_lines: f64,
    pub reserve_tokens: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VectorEntry {
    pub id: String,
    pub vector: Vec<f64>,
    pub chunk: Chunk,
    pub added_at: f64,
    pub access_count: f64,
    pub last_accessed_at: Option<f64>,
}

str_union!(DistanceMetric {
    Cosine = "cosine",
    Euclidean = "euclidean",
    Dot = "dot",
});

#[derive(Clone, Debug, PartialEq)]
pub struct VectorSearchHit {
    pub id: String,
    pub chunk: Chunk,
    pub score: f64,
    pub distance_metric: Option<DistanceMetric>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VectorStoreStats {
    pub total_vectors: f64,
    pub dimensions: f64,
    pub index_type: String,
    pub memory_used_bytes: f64,
    pub quantization_type: Option<String>,
    pub compression_ratio: Option<f64>,
    pub average_search_time_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddingUsage {
    pub total_tokens: f64,
    pub prompt_tokens: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddingBatch {
    pub embeddings: Vec<Vec<f64>>,
    pub usage: EmbeddingUsage,
    pub model: Option<String>,
    pub dimensions: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IndexingStats {
    pub total_files: f64,
    pub total_chunks: f64,
    pub indexed_at: f64,
    pub duration_ms: f64,
    pub changed_files: f64,
    pub errors: Vec<IndexingError>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IndexingError {
    pub file_path: String,
    pub error: JsString,
    pub line: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IndexingProgress {
    pub current_file: String,
    pub files_processed: f64,
    pub total_files: f64,
    pub chunks_created: f64,
    pub percentage: f64,
}

/// The extensions the code pipeline has a chunker for.
pub const RAG_INDEXABLE_EXTENSIONS: [&str; 1] = [".cs"];

pub fn is_rag_indexable_file(file_path: &str) -> bool {
    let slash = file_path.rfind(['/', '\\']);
    match file_path.rfind('.') {
        Some(dot) if slash.is_none_or(|slash| dot > slash) => {
            let extension = file_path.get(dot..).map(sb_js::to_lower_case);
            extension.is_some_and(|e| RAG_INDEXABLE_EXTENSIONS.contains(&e.as_str()))
        }
        _ => false,
    }
}

/// The token heuristic of `common/token-estimator.ts`.
pub fn estimate_tokens(text: &JsString) -> f64 {
    // A lone surrogate and its replacement are each one unit and neither is CJK.
    estimate_text_tokens(&text.to_string_lossy())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedFile {
    pub file_path: String,
    pub file_content_hash: Option<String>,
}

/// One row for each file, with its hash unless the chunks disagree or have none.
pub fn collect_indexed_files<'a>(
    chunks: impl IntoIterator<Item = &'a BaseChunk>,
) -> Vec<IndexedFile> {
    let mut files: Vec<(&str, Option<&String>, bool)> = Vec::new();
    let mut by_file = std::collections::HashMap::new();
    for chunk in chunks {
        let hash = chunk.file_content_hash.as_ref();
        let at = *by_file.entry(chunk.file_path.as_str()).or_insert_with(|| {
            files.push((&chunk.file_path, hash, true));
            files.len() - 1
        });
        if let Some(seen) = files.get_mut(at)
            && seen.1 != hash
        {
            seen.2 = false;
        }
    }
    files
        .into_iter()
        .map(|(file_path, hash, agreed)| IndexedFile {
            file_path: file_path.to_owned(),
            file_content_hash: hash.filter(|_| agreed).cloned(),
        })
        .collect()
}
