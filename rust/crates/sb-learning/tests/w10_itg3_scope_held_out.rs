//! The cross-session scope of the learning store on drawn instincts
//! (`fixtures/sb-app/W10-ITG3/learning-scope-held-out.ts`): what each scope query returns, in
//! its order, the age notices, and what the matcher scores, merges and tells.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::learning::types::{Instinct, InstinctStats, PatternMatch, ScopeFilterMode};
use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::learning::matching::pattern_matcher::*;
use sb_learning::learning::storage::learning_storage::*;
use sb_replay::{Case, Outcome, TempDir, object};
use sb_rt::{Emit, Task, start};
use sb_sqlite::Db;

fn text(of: &Value, key: &str) -> Option<String> {
    of.get(key)?.as_str().map(JsString::to_string_lossy)
}

fn number(of: &Value, key: &str) -> Option<f64> {
    of.get(key)?.as_number()
}

fn list<'a>(of: &'a Value, key: &str) -> &'a [Value] {
    of.get(key).unwrap().as_array().unwrap_or_default()
}

fn numbers(of: &Value, key: &str) -> Option<Vec<f64>> {
    let items = of.get(key)?.as_array()?;
    Some(items.iter().map(|n| n.as_number().unwrap()).collect())
}

fn filter(of: &Value) -> ScopeFilterMode {
    match text(of, "filter").unwrap().as_str() {
        "project-only" => ScopeFilterMode::ProjectOnly,
        "project+universal" => ScopeFilterMode::ProjectAndUniversal,
        "all" => ScopeFilterMode::All,
        other => panic!("filter {other}"),
    }
}

fn or_null(value: Option<&str>) -> Value {
    value.map_or(Value::Null, Value::from)
}

fn instinct(of: &Value) -> Instinct {
    let word = |key: &str| text(of, key).unwrap();
    let first = of.get("first").unwrap();
    Instinct {
        id: word("id").as_str().into(),
        name: word("id").as_str().into(),
        r#type: word("type").as_str().into(),
        status: word("status").as_str().into(),
        confidence: number(of, "confidence").unwrap(),
        trigger_pattern: word("trigger").as_str().into(),
        action: word("action").as_str().into(),
        context_conditions: Vec::new(),
        stats: InstinctStats::default(),
        created_at: number(of, "created").unwrap(),
        updated_at: number(of, "updated").unwrap(),
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: numbers(of, "embedding"),
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: of.get("seed").unwrap().as_bool(),
        scope_type: text(first, "type").map(|t| t.as_str().into()),
        user_id: text(first, "user"),
    }
}

#[derive(Default)]
struct Events(RefCell<Vec<Value>>);

impl Events {
    fn taken(&self) -> Value {
        Value::Array(self.0.take())
    }
}

impl Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        self.0.borrow_mut().push(Value::Array(match event {
            LearningEvent::InstinctAgeExpired(e) => vec![
                "instinct:age_expired".into(),
                e.instinct_id.as_str().into(),
                Value::Number(e.age_days),
                Value::Number(e.max_age_days),
                Value::Number(e.timestamp),
            ],
            LearningEvent::InstinctMerged(e) => vec![
                "instinct:merged".into(),
                e.winner.id.as_str().into(),
                e.loser_id.as_str().into(),
                Value::String(e.reason.clone()),
                Value::Number(e.timestamp),
            ],
            _ => panic!("another event"),
        }));
    }
}

/// An embedder that answers one vector.
struct Fixed(Vec<f64>);

impl EmbedderLike for Fixed {
    fn embed(&self, _: JsString) -> Task<Result<EmbeddingVector, AppError>> {
        let vector = self.0.clone();
        start(async move {
            let dimensions = vector.len() as f64;
            Ok(EmbeddingVector { vector, dimensions })
        })
    }
}

fn queried(storage: &LearningStorage, events: &Events, q: &Value) -> Value {
    let mut query = ScopeQuery::new(text(q, "project").unwrap(), filter(q));
    query.max_age_days = number(q, "age");
    query.min_confidence = number(q, "floor");
    query.user_id = text(q, "user");
    query.status = q.get("status").and_then(Value::as_array).map(|items| {
        let words = items.iter().map(|s| s.as_str().unwrap().to_string_lossy());
        words.map(|s| s.as_str().into()).collect()
    });
    query.event_bus = Some(events);
    let found = storage.get_instincts_for_scope(&query).unwrap();
    let rows = found.iter().map(|i| {
        Value::Array(vec![
            i.id.as_str().into(),
            Value::Number(i.confidence),
            or_null(i.scope_type.as_ref().map(|t| t.as_str())),
            or_null(i.user_id.as_deref()),
        ])
    });
    Value::Array(vec![Value::Array(rows.collect()), events.taken()])
}

fn matched(m: &PatternMatch) -> Value {
    let fields = m.matched_fields.iter().map(|f| f.as_str().into());
    Value::Array(vec![
        m.id.as_str().into(),
        m.r#type.as_str().into(),
        Value::Number(m.confidence),
        Value::Number(m.relevance),
        Value::String(m.match_reason.clone()),
        Value::Array(fields.collect()),
        Value::Number(m.priority),
    ])
}

async fn asked(storage: &LearningStorage, events: &Rc<Events>, a: &Value) -> Vec<Value> {
    let options = PatternMatcherOptions {
        embedder: numbers(a, "vector").map(|v| Rc::new(Fixed(v)) as Rc<dyn EmbedderLike>),
        event_bus: Some(events.clone()),
    };
    let scope = ScopeContext {
        project_path: text(a, "project").unwrap(),
        scope_filter: filter(a),
        user_id: text(a, "user"),
        max_age_days: number(a, "age"),
        recency_boost: number(a, "recency").unwrap(),
        scope_boost: number(a, "boost").unwrap(),
        current_boot_count: None,
        current_session_id: None,
    };
    let asked = SimilarOptions {
        scope: Some(scope),
        min_similarity: number(a, "bar"),
        max_results: number(a, "most"),
        type_filter: text(a, "type").map(|t| t.as_str().into()),
        query_is_request: a.get("request").unwrap().as_bool().unwrap(),
        ..Default::default()
    };
    let words = a.get("text").unwrap().as_str().unwrap().clone();
    let matcher = PatternMatcher::new(storage.clone(), options);
    let matches = matcher.find_similar_instincts(words, asked).await.unwrap();
    vec![
        Value::Array(matches.iter().map(matched).collect()),
        events.taken(),
    ]
}

async fn learning(input: Value) -> Value {
    let home = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let storage = LearningStorage::with_strada_home(db, ":memory:", home.join("home"));
    storage.initialize().unwrap();
    for of in list(&input, "instincts") {
        let held = instinct(of);
        let project = text(of.get("first").unwrap(), "project");
        storage.create_instinct(&held, project.as_deref()).unwrap();
        for s in list(of, "more") {
            let (project, kind) = (text(s, "project").unwrap(), text(s, "type"));
            let user = text(s, "user");
            storage
                .add_instinct_scope_v2(held.id.as_str(), &project, kind.as_deref(), user.as_deref())
                .unwrap();
        }
    }
    let ids: Vec<String> = list(&input, "instincts")
        .iter()
        .map(|i| text(i, "id").unwrap())
        .collect();
    let events = Rc::new(Events::default());
    let queries = list(&input, "queries");
    let found = queries.iter().map(|q| queried(&storage, &events, q));
    let found = Value::Array(found.collect());
    let counts = ids
        .iter()
        .map(|id| Value::Number(storage.get_instinct_scope_count(id).unwrap()));
    let counts = Value::Array(counts.collect());
    let mut answers = Vec::new();
    for a in list(&input, "asks") {
        let mut answer = asked(&storage, &events, a).await;
        let left = ids.iter().map(|id| {
            let held = storage.get_instinct(id).unwrap();
            or_null(held.as_ref().map(|i| i.status.as_str()))
        });
        answer.push(Value::Array(left.collect()));
        answers.push(Value::Array(answer));
    }
    storage.close().unwrap();
    object([
        ("found", found),
        ("counts", counts),
        ("matched", Value::Array(answers)),
    ])
}

fn replayed(case: &Case) -> Outcome {
    let answer = Rc::new(RefCell::new(Value::Null));
    let (kept, input) = (answer.clone(), case.input.clone());
    sb_rt::run(async move {
        // The recording's clock: the timers' own, moved on to its time.
        sb_rt::use_virtual_time();
        let now = number(&input, "now").unwrap();
        while sb_rt::date_now() < now {
            sb_rt::sleep((now - sb_rt::date_now()).min(1e9)).await;
        }
        let value = learning(input).await;
        *kept.borrow_mut() = value;
    })
    .unwrap();
    Outcome::Ok(answer.replace(Value::Null))
}

#[test]
fn scope_queries_and_matches_are_the_original_s() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W10-ITG3/learning-scope-held-out.json");
    sb_replay::assert_replay(&path, replayed);
}
