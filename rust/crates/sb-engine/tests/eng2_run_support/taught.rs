//! What a taught world's run reads, as `check-taught.ts` makes it: the soul loader over real files
//! and the instinct retriever over a real store.

use std::rc::Rc;

use sb_contracts::learning::types::{Instinct, InstinctStats, ScopeFilterMode, ScopeType};
use sb_js::json::Value;
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::learning::matching::pattern_matcher::{
    PatternMatcher, PatternMatcherOptions, ScopeContext,
};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_prompt::agents::soul::soul_loader::{SoulLoader, SoulLoaderOptions};
use sb_replay::TempDir;
use sb_sqlite::Db;

use super::common_eng2::{flag, items, js_text, number, some, text};

const DAY: f64 = 86_400_000.0;

pub struct Taught {
    _dir: TempDir,
    pub soul: Rc<SoulLoader>,
    pub retriever: Option<InstinctRetriever>,
}

impl Taught {
    pub fn of(x: &Value) -> Option<Self> {
        if !flag(x, "untimed") {
            return None;
        }
        let dir = TempDir::new().unwrap();
        let profiles = dir.join(".strada-memory/profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        for (name, content) in [
            ("formal", "\n  Speak formally. é𝔘  \n".to_owned()),
            ("blank", " \n ".to_owned()),
            ("huge", "h".repeat(20_000)),
        ] {
            std::fs::write(format!("{profiles}/{name}.md"), content).unwrap();
        }
        let root = dir.join("");
        let soul = SoulLoader::new(&root, SoulLoaderOptions::default());
        let retriever = some(x, "instincts").map(|spec| retriever(&dir, spec));
        Some(Self {
            _dir: dir,
            soul,
            retriever,
        })
    }
}

fn retriever(dir: &TempDir, spec: &Value) -> InstinctRetriever {
    let storage = LearningStorage::with_strada_home(
        Db::spawn().unwrap(),
        dir.join("learning.db"),
        dir.join("home"),
    );
    storage.initialize().unwrap();
    let now = sb_rt::date_now();
    for row in items(spec, "rows") {
        let project = text(row, "project");
        storage
            .create_instinct(&instinct(row, now), project.as_deref())
            .unwrap();
    }
    storage.flush().unwrap();
    if flag(spec, "closed") {
        storage.close().unwrap();
    }
    let scope_context = some(spec, "scope").map(|scope| ScopeContext {
        project_path: "/projects/eng2".to_owned(),
        scope_filter: match text(scope, "filter").unwrap().as_str() {
            "project-only" => ScopeFilterMode::ProjectOnly,
            "project+universal" => ScopeFilterMode::ProjectAndUniversal,
            _ => ScopeFilterMode::All,
        },
        user_id: None,
        max_age_days: Some(90.0),
        recency_boost: 1.2,
        scope_boost: 1.5,
        current_boot_count: number(scope, "boot"),
        current_session_id: text(scope, "session"),
    });
    InstinctRetriever::new(
        PatternMatcher::new(storage.clone(), PatternMatcherOptions::default()),
        InstinctRetrieverOptions {
            scope_context,
            storage: Some(storage),
            ..InstinctRetrieverOptions::default()
        },
    )
}

fn instinct(row: &Value, now: f64) -> Instinct {
    let at = now - number(row, "age").unwrap() * DAY;
    Instinct {
        id: text(row, "id").unwrap(),
        name: js_text(row, "name").unwrap(),
        r#type: text(row, "type").unwrap().as_str().into(),
        status: text(row, "status").unwrap().as_str().into(),
        confidence: number(row, "confidence").unwrap(),
        trigger_pattern: js_text(row, "trigger").unwrap(),
        action: js_text(row, "action").unwrap(),
        context_conditions: Vec::new(),
        stats: InstinctStats {
            times_suggested: 10.0,
            times_applied: 8.0,
            times_failed: 2.0,
            success_rate: 0.8,
            average_execution_ms: 100.0,
            ..InstinctStats::default()
        },
        created_at: at,
        updated_at: at,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: number(row, "boot"),
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: text(row, "scope").map(|scope| match scope.as_str() {
            "user" => ScopeType::User,
            "project" => ScopeType::Project,
            _ => ScopeType::Global,
        }),
        user_id: text(row, "user"),
    }
}
