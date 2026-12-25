//! Shapes whose literals name every field, so that a field too many or too few does not compile.

use sb_contracts::learning::types::{VerdictDimensions, VerdictOverrides};
use sb_contracts::memory::memory_interface::*;
use sb_contracts::memory::unified::unified_memory_interface::*;
use sb_js::JsString;
use sb_js::json::Object;

fn state() -> UnifiedState {
    UnifiedState {
        embedding_provenance: None,
        domain: None,
        tier: MemoryTier::Ephemeral,
        expires_at: None,
        importance_score: 0.5,
        decayed_at: None,
        persistent_origin: None,
        hnsw_index: Some(0.0),
        version: Some(1.0),
    }
}

fn note() -> NoteFields {
    NoteFields {
        kind: NoteKind::Note,
        title: None,
        source: JsString::from("user"),
    }
}

/// A row without a vector keeps none, apart from one whose vector is empty.
#[test]
fn a_unified_entry_has_one_vector_or_none() {
    for embedding in [None, Some(Vec::new()), Some(vec![0.5, 1.0])] {
        let entry = UnifiedNoteMemoryEntry {
            base: MemoryEntryBase {
                id: "m1".to_owned(),
                content: JsString::from("text"),
                created_at: 1.0,
                last_accessed_at: Some(1.0),
                access_count: 0.0,
                tags: Vec::new(),
                importance: MemoryImportance::Medium,
                archived: false,
                embedding: embedding.clone(),
                metadata: Object::new(),
                chat_id: Some("default".to_owned()),
                user_id: None,
                project_id: None,
                shared: None,
                unified: None,
                read_from: Object::new(),
            },
            state: state(),
            body: note(),
        };
        let given = entry.into_memory_entry();
        assert_eq!(given.base.embedding, embedding);
        assert_eq!(given.base.unified.as_deref(), Some(&state()));
    }
}

#[test]
fn a_new_unified_entry_can_leave_its_vector_to_the_store() {
    let new = NewUnifiedEntry {
        entry: NewMemoryEntry {
            content: JsString::from("text"),
            last_accessed_at: None,
            tags: Vec::new(),
            importance: MemoryImportance::High,
            archived: false,
            embedding: None,
            metadata: Object::new(),
            chat_id: None,
            user_id: None,
            project_id: None,
            shared: Some(true),
            body: note().into(),
            read_from: Object::new(),
        },
        state: state(),
        created_at: None,
    };
    assert_eq!(new.entry.embedding, None);
}

/// None of these is read back from a stored object.
#[test]
fn values_never_read_back_hold_only_their_members() {
    let tier = PartialTierConfig {
        max_entries: Some(1.0),
        default_ttl: None,
        use_hnsw: None,
        compression_level: None,
    };
    let dimensions = VerdictDimensions {
        efficiency: 0.5,
        correctness: 0.5,
        quality: 0.5,
        best_practices: 0.5,
        innovation: None,
        maintainability: None,
    };
    let overrides = VerdictOverrides {
        manual_override: Some(true),
        previous_verdict_id: None,
        reason: None,
    };
    assert_eq!(tier.max_entries, Some(1.0));
    assert_eq!(dimensions.innovation, None);
    assert_eq!(overrides.manual_override, Some(true));
}
