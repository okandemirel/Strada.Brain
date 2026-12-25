//! `rag/docs/doc-rag.interface.ts`.

use sb_js::json::Value;

use crate::open_union::open_union;
use crate::rag::types::{ChunkOf, DocFields, SearchOptions};

open_union!(DocSourceType {
    FrameworkReadme = "framework_readme",
    FrameworkChangelog = "framework_changelog",
    FrameworkDocs = "framework_docs",
    XmlDocComment = "xml_doc_comment",
    FrameworkExample = "framework_example",
    ApiSummary = "api_summary",
    ProjectReadme = "project_readme",
    ProjectDocs = "project_docs",
});

#[derive(Clone, Debug, PartialEq)]
pub struct FrameworkDocFields {
    pub doc: DocFields,
    /// Such as "strada.core".
    pub package_name: String,
    pub package_version: String,
    pub doc_source: DocSourceType,
}

pub type FrameworkDocChunk = ChunkOf<FrameworkDocFields>;

/// Whether an object has `packageName` and `docSource` members, whatever they hold. A `Chunk`
/// says this with its `FrameworkDoc` body.
pub fn is_framework_doc_chunk(chunk: &Value) -> bool {
    // An array has neither.
    chunk
        .as_object()
        .is_some_and(|o| o.contains_key("packageName") && o.contains_key("docSource"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackageRoot {
    pub name: String,
    pub path: String,
    pub version: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameworkSearchOptions {
    pub search: SearchOptions,
    pub package_filter: Option<Vec<String>>,
    pub framework_only: Option<bool>,
    pub project_only: Option<bool>,
    pub preferred_sources: Option<Vec<DocSourceType>>,
}

/// Source priority scores for reranking, in the order of the source's object.
pub const DOC_SOURCE_PRIORITY: [(DocSourceType, f64); 8] = [
    (DocSourceType::FrameworkReadme, 1.0),
    (DocSourceType::FrameworkDocs, 0.95),
    (DocSourceType::ApiSummary, 0.90),
    (DocSourceType::XmlDocComment, 0.85),
    (DocSourceType::FrameworkExample, 0.80),
    (DocSourceType::FrameworkChangelog, 0.60),
    (DocSourceType::ProjectReadme, 0.40),
    (DocSourceType::ProjectDocs, 0.35),
];
