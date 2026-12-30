//! `supervisor/__tests__/provider-assigner-free-seats.test.ts`: free seats first in the
//! supervisor's node assignment. Model ids are invented; "-free" is what the cost model reads.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock, PoisonError};

use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, TaggedGoalNode,
};
use sb_js::json::{self, Value};
use sb_orchestrate::supervisor::provider_assigner::{
    DEFAULT_DIVERSITY_CAP, Liveness, ProviderAssigner, ProviderDescriptor, registry_liveness,
};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};

use CapabilityTag::{CodeGen, Creative, LongContext, Reasoning, ToolUse, Vision};

const PAID_SWITCH: &str = "Free seats unavailable — routing to paid seats";
const FREE_BACK: &str = "Free seat available again — paid seats held back";

fn logger() -> &'static sb_log::Logger {
    static DIR: OnceLock<sb_replay::TempDir> = OnceLock::new();
    let dir = DIR.get_or_init(|| sb_replay::TempDir::new().unwrap());
    sb_log::create_logger("debug", &dir.join("test.log")).unwrap()
}

/// The log is the process's: one test at a time, each behind its own mark.
fn world(body: impl FnOnce()) {
    static SERIAL: Mutex<usize> = Mutex::new(0);
    let mut tests = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    *tests += 1;
    logger()
        .info(format!("-- test {tests}").as_str(), None)
        .unwrap();
    body();
}

/// The meta of this test's lines at `level` with exactly this message.
fn lines(level: &str, message: Option<&str>) -> Vec<Option<Value>> {
    let entries = logger().ring_buffer();
    let start = entries
        .iter()
        .rposition(|e| e.message.to_string_lossy().starts_with("-- test "))
        .map_or(0, |i| i + 1);
    entries[start..]
        .iter()
        .filter(|e| e.level.name() == level)
        .filter(|e| message.is_none_or(|m| e.message.to_string_lossy() == m))
        .map(|e| e.meta.clone().map(Value::Object))
        .collect()
}

fn warnings() -> usize {
    lines("warn", Some(PAID_SWITCH)).len()
}

fn seat(name: &str, model: &str, value: f64) -> ProviderDescriptor {
    ProviderDescriptor {
        name: name.to_owned(),
        model: model.to_owned(),
        scores: [
            Reasoning,
            Vision,
            CodeGen,
            ToolUse,
            LongContext,
            CapabilityTag::Speed,
            CapabilityTag::Cost,
            CapabilityTag::Quality,
            Creative,
        ]
        .into_iter()
        .map(|tag| (tag, if tag == Vision { 0.0 } else { value }))
        .collect(),
    }
}

/// The paid seat ranks first on every profile.
fn paid() -> ProviderDescriptor {
    seat("opencode2", "gamma-pro", 0.95)
}

fn free_seats() -> [ProviderDescriptor; 2] {
    [
        seat("opencode", "alpha-coder-free", 0.6),
        seat("opencode3", "beta-chat-free", 0.5),
    ]
}

fn seats() -> Vec<ProviderDescriptor> {
    let [a, b] = free_seats();
    vec![paid(), a, b]
}

fn assigner(providers: Vec<ProviderDescriptor>, is_live: Liveness) -> ProviderAssigner {
    ProviderAssigner::new(providers, is_live, None)
}

fn node(i: usize, primary: &[CapabilityTag], preference: Preference) -> TaggedGoalNode {
    TaggedGoalNode {
        node: GoalNode {
            id: format!("n{i}"),
            parent_id: None,
            task: format!("Task {i}").as_str().into(),
            depends_on: Vec::new(),
            depth: 0.0,
            status: GoalStatus::Pending,
            result: None,
            error: None,
            created_at: 0.0,
            updated_at: 0.0,
            started_at: None,
            completed_at: None,
            retry_count: None,
            redecomposition_count: None,
            review_status: None,
            review_iterations: None,
        },
        capability_profile: CapabilityProfile {
            primary: primary.to_vec(),
            preference,
            confidence: 0.9,
            source: CapabilitySource::Heuristic,
        },
        time_budget_notice: None,
        assigned_provider: None,
        assigned_model: None,
    }
}

fn plan(count: usize) -> Vec<TaggedGoalNode> {
    let profiles: [(&[CapabilityTag], Preference); 5] = [
        (&[Reasoning], Preference::Quality),
        (&[CodeGen], Preference::Speed),
        (&[ToolUse, CodeGen], Preference::Quality),
        (&[LongContext], Preference::Cost),
        (&[Creative], Preference::Quality),
    ];
    (0..count)
        .map(|i| {
            let (primary, preference) = profiles[i % profiles.len()];
            node(i, primary, preference)
        })
        .collect()
}

/// `countBy(assigner.assignNodes(plan(count)))`.
fn counts(assigner: &ProviderAssigner, count: usize) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for node in assigner
        .assign_nodes(&plan(count), DEFAULT_DIVERSITY_CAP, None)
        .unwrap()
    {
        let key = node
            .assigned_provider
            .unwrap_or_else(|| "unassigned".to_owned());
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
}

fn expected(entries: &[(&str, usize)]) -> BTreeMap<String, usize> {
    entries
        .iter()
        .map(|&(name, n)| (name.to_owned(), n))
        .collect()
}

#[test]
fn gives_no_node_of_a_10_node_plan_to_the_paid_seat_while_both_free_seats_are_healthy() {
    world(|| {
        let assigner = assigner(seats(), Rc::new(|_| true));
        assert_eq!(counts(&assigner, 10).get("opencode2"), None);
        assert_eq!(warnings(), 0);
    });
}

#[test]
fn keeps_the_diversity_cap_working_between_the_free_seats_default_cap_0_6_6_and_4() {
    world(|| {
        let assigner = assigner(seats(), Rc::new(|_| true));
        assert_eq!(
            counts(&assigner, 10),
            expected(&[("opencode", 6), ("opencode3", 4)])
        );
    });
}

#[test]
fn puts_every_node_on_the_one_live_free_seat_when_the_other_free_seat_is_benched() {
    world(|| {
        let assigner = assigner(seats(), Rc::new(|name| name != "opencode3"));
        assert_eq!(counts(&assigner, 10), expected(&[("opencode", 10)]));
        assert_eq!(warnings(), 0);
    });
}

#[test]
fn opens_the_paid_seat_only_when_both_free_seats_are_benched_and_logs_the_switch_once() {
    world(|| {
        let assigner = assigner(seats(), Rc::new(|name| name == "opencode2"));
        for _ in 0..3 {
            assert_eq!(counts(&assigner, 10), expected(&[("opencode2", 10)]));
        }
        let switched = lines("warn", Some(PAID_SWITCH));
        assert_eq!(switched.len(), 1);
        let meta = switched[0].as_ref().unwrap();
        let shown = |key: &str| json::stringify(meta.get(key).unwrap()).unwrap();
        assert_eq!(shown("component"), r#""supervisor""#);
        assert_eq!(
            shown("freeSeats"),
            r#"["opencode:alpha-coder-free","opencode3:beta-chat-free"]"#
        );
        assert_eq!(shown("paidSeats"), r#"["opencode2:gamma-pro"]"#);
    });
}

#[test]
fn keeps_the_paid_seat_closed_when_the_health_registry_knows_nothing_and_opens_it_on_a_recorded_429_quota()
 {
    world(|| {
        sb_rt::run(async {
            let registry =
                ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
            let assigner = assigner(seats(), registry_liveness(Some(registry.clone())));
            let paid_only = expected(&[("opencode2", 10)]);

            // Unknown health is not a bench.
            assert_eq!(counts(&assigner, 10).get("opencode2"), None);

            registry.record_free_tier_exhausted("opencode", "429 free tier exhausted");
            registry.record_quota_exhausted("opencode3", "quota exceeded");
            assert_eq!(counts(&assigner, 10), paid_only);
            assert_eq!(counts(&assigner, 10), paid_only);
            assert_eq!(warnings(), 1);

            // A free seat comes back: one line, and the paid seat is held back again.
            registry.clear_provider_state("opencode");
            assert_eq!(counts(&assigner, 10), expected(&[("opencode", 10)]));
            assert_eq!(lines("info", Some(FREE_BACK)).len(), 1);

            // Benched again: a second switch, a second line.
            registry.record_quota_exhausted("opencode", "quota exceeded");
            assert_eq!(counts(&assigner, 10), paid_only);
            assert_eq!(warnings(), 2);
        })
        .unwrap();
    });
}

#[test]
fn leaves_a_plan_with_no_free_seat_as_it_was_the_cap_still_spreads_paid_seats_nothing_is_logged() {
    world(|| {
        let paid_only = vec![
            seat("claude", "model-a", 0.9),
            seat("deepseek", "model-b", 0.7),
        ];
        let assigner = assigner(paid_only, Rc::new(|_| true));
        assert_eq!(
            counts(&assigner, 10),
            expected(&[("claude", 6), ("deepseek", 4)])
        );
        assert!(lines("warn", None).is_empty());
        assert!(lines("info", None).is_empty());
    });
}

#[test]
fn leaves_a_node_only_a_paid_seat_could_serve_unassigned_rather_than_opening_the_paid_seat() {
    world(|| {
        let mut vision_paid = paid();
        for (tag, score) in &mut vision_paid.scores {
            if *tag == Vision {
                *score = 0.9;
            }
        }
        let [a, b] = free_seats();
        let assigner = assigner(vec![vision_paid, a, b], Rc::new(|_| true));
        let assigned = assigner
            .assign_nodes(
                &[node(0, &[Vision], Preference::Quality)],
                DEFAULT_DIVERSITY_CAP,
                None,
            )
            .unwrap();
        assert_eq!(assigned[0].assigned_provider, None);
    });
}
