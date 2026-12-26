//! What a memory manager and a code index find.

use sb_contracts::memory::entry::*;
use sb_contracts::memory::query::RetrievalResult;
use sb_contracts::rag::types::*;
use sb_js::JsString;
use sb_js::json::Object;

pub fn entry(content: &JsString) -> RetrievalResult {
    RetrievalResult {
        entry: MemoryEntry {
            base: MemoryEntryBase {
                id: format!("mem-{}", content.to_string_lossy()),
                content: content.clone(),
                created_at: sb_rt::date_now(),
                last_accessed_at: None,
                access_count: 1.0,
                tags: Vec::new(),
                importance: MemoryImportance::Medium,
                archived: false,
                embedding: None,
                metadata: Object::new(),
                chat_id: None,
                user_id: None,
                project_id: None,
                shared: None,
                unified: None,
                read_from: Object::new(),
            },
            body: MemoryEntryBody::Note(NoteFields {
                kind: NoteKind::Note,
                title: Some(content.clone()),
                source: JsString::from("test"),
            }),
        },
        score: 0.8,
        match_reason: None,
        matched_terms: None,
    }
}

pub fn chunk(content: &JsString) -> SearchResult {
    SearchResult {
        chunk: Chunk {
            base: BaseChunk {
                id: format!("chunk-{}", content.to_string_lossy()),
                content: content.clone(),
                content_hash: String::new(),
                file_content_hash: None,
                file_path: "/test/file.ts".to_owned(),
                indexed_at: 0.0,
                embedding: None,
                read_from: Object::new(),
            },
            body: ChunkBody::Generic(GenericFields {
                metadata: Object::new(),
            }),
        },
        vector_score: 0.8,
        rerank_score: None,
        final_score: 0.8,
        matched_keywords: None,
        match_explanation: None,
    }
}
