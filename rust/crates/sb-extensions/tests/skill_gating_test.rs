//! `src/skills/skill-gating.test.ts`. The original mocks `execFileNoThrow`; here a [`Host`]
//! stands in, which answers every command with one exit code and records it.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::skill_gating::{GateResult, GateWorld, check_gates};
use sb_js::json;
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};

#[derive(Default)]
struct Which {
    exit_code: Cell<i32>,
    calls: RefCell<Vec<Vec<String>>>,
}

struct Done;

impl Child for Done {
    fn pid(&self) -> Option<i32> {
        Some(1)
    }
    fn kill(&self, _signal: &str) -> bool {
        false
    }
}

impl Host for Which {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        String::new()
    }
    fn exists(&self, _path: &str) -> bool {
        false
    }
    fn now(&self) -> f64 {
        0.0
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        let mut call = vec![spec.file];
        call.extend(spec.args);
        self.calls.borrow_mut().push(call);
        let status = ExitStatus {
            code: Some(self.exit_code.get()),
            signal: None,
        };
        sb_rt::set_timeout(0.0, move || {
            listener(ChildEvent::StdoutEnd);
            listener(ChildEvent::StderrEnd);
            listener(ChildEvent::Exit(status.clone()));
            listener(ChildEvent::Close(status));
        });
        Ok(Rc::new(Done))
    }
    fn kill(&self, _pid: f64, _signal: &str) -> bool {
        false
    }
}

struct Gates {
    which: Rc<Which>,
    env: Rc<ProcessEnv>,
}

impl Gates {
    fn new() -> Self {
        Gates {
            which: Rc::default(),
            env: ProcessEnv::from_entries(Vec::new()),
        }
    }

    /// `checkGates(requires, config, active)`, the first two as JSON.
    fn check(
        &self,
        requires: Option<&str>,
        config: Option<&str>,
        active: Option<&[&str]>,
    ) -> GateResult {
        let world = GateWorld {
            env: self.env.clone(),
            host: self.which.clone(),
        };
        let parsed = |text: &str| json::parse(text).unwrap();
        let requires = requires.map(parsed);
        let config = config.map(parsed).and_then(|c| c.as_object().cloned());
        let active: Option<HashSet<String>> =
            active.map(|a| a.iter().map(|s| (*s).to_owned()).collect());
        sb_rt::run(async move {
            check_gates(&world, requires.as_ref(), config.as_ref(), active.as_ref())
                .await
                .unwrap()
        })
        .unwrap()
    }
}

fn unevaluated(result: &GateResult) -> Vec<String> {
    result.unevaluated.clone().unwrap_or_default()
}

fn any(list: &[String], word: &str) -> bool {
    list.iter().any(|r| r.contains(word))
}

fn malformed(requires: &str, reason: &str) {
    let gates = Gates::new();
    let result = gates.check(Some(requires), Some("{}"), Some(&[]));
    assert!(!result.passed);
    assert_eq!(result.reasons.len(), 1, "{:?}", result.reasons);
    assert!(any(&result.reasons, reason), "{:?}", result.reasons);
    assert!(gates.which.calls.borrow().is_empty());
}

#[test]
fn gates_a_malformed_bins_scalar() {
    malformed(
        r#"{"bins":"gh"}"#,
        "requires.bins must be an array of strings",
    );
}

#[test]
fn gates_a_malformed_env_scalar() {
    malformed(
        r#"{"env":"API_TOKEN"}"#,
        "requires.env must be an array of strings",
    );
}

#[test]
fn gates_a_malformed_config_scalar() {
    malformed(
        r#"{"config":"llm.apiKey"}"#,
        "requires.config must be an array of strings",
    );
}

#[test]
fn gates_a_malformed_skills_scalar() {
    malformed(
        r#"{"skills":"other"}"#,
        "requires.skills must be an array of strings",
    );
}

#[test]
fn gates_a_malformed_bins_list_with_non_strings() {
    malformed(
        r#"{"bins":["gh",3]}"#,
        "requires.bins must be an array of strings (got a list with non-string entries)",
    );
}

#[test]
fn returns_passed_when_requirements_are_undefined() {
    let result = Gates::new().check(None, None, None);
    assert!(result.passed);
    assert!(result.reasons.is_empty());
}

#[test]
fn returns_passed_when_requirements_object_is_empty() {
    let result = Gates::new().check(Some("{}"), None, None);
    assert!(result.passed);
    assert!(result.reasons.is_empty());
}

#[test]
fn passes_when_all_required_binaries_are_found() {
    let gates = Gates::new();
    let result = gates.check(Some(r#"{"bins":["node"]}"#), None, None);
    assert!(result.passed);
    assert!(result.reasons.is_empty());
    assert_eq!(*gates.which.calls.borrow(), [["which", "node"]]);
}

#[test]
fn fails_with_reason_when_a_binary_is_not_found() {
    let gates = Gates::new();
    gates.which.exit_code.set(1);
    let result = gates.check(Some(r#"{"bins":["nonexistent-tool"]}"#), None, None);
    assert!(!result.passed);
    assert_eq!(result.reasons.len(), 1);
    assert!(any(&result.reasons, "nonexistent-tool"));
}

#[test]
fn reports_multiple_missing_binaries() {
    let gates = Gates::new();
    gates.which.exit_code.set(1);
    let result = gates.check(Some(r#"{"bins":["missing-a","missing-b"]}"#), None, None);
    assert!(!result.passed);
    assert_eq!(result.reasons.len(), 2);
    assert!(any(&result.reasons, "missing-a"));
    assert!(any(&result.reasons, "missing-b"));
}

#[test]
fn passes_when_required_env_vars_are_set() {
    let gates = Gates::new();
    gates.env.set("SKILL_TEST_VAR", "hello");
    let result = gates.check(Some(r#"{"env":["SKILL_TEST_VAR"]}"#), None, None);
    assert!(result.passed);
    assert!(result.reasons.is_empty());
}

#[test]
fn fails_when_a_required_env_var_is_missing() {
    let result = Gates::new().check(Some(r#"{"env":["SKILL_MISSING_VAR"]}"#), None, None);
    assert!(!result.passed);
    assert_eq!(result.reasons.len(), 1);
    assert!(any(&result.reasons, "SKILL_MISSING_VAR"));
}

#[test]
fn fails_when_a_required_env_var_is_empty_string() {
    let gates = Gates::new();
    gates.env.set("SKILL_EMPTY_VAR", "");
    let result = gates.check(Some(r#"{"env":["SKILL_EMPTY_VAR"]}"#), None, None);
    assert!(!result.passed);
    assert!(result.reasons[0].contains("SKILL_EMPTY_VAR"));
}

#[test]
fn passes_when_required_config_keys_exist() {
    let result = Gates::new().check(
        Some(r#"{"config":["llm.apiKey"]}"#),
        Some(r#"{"llm":{"apiKey":"not-a-key","provider":"openai"}}"#),
        None,
    );
    assert!(result.passed);
    assert!(result.reasons.is_empty());
}

#[test]
fn fails_when_a_required_config_key_is_missing() {
    let result = Gates::new().check(
        Some(r#"{"config":["llm.apiKey"]}"#),
        Some(r#"{"llm":{"provider":"openai"}}"#),
        None,
    );
    assert!(!result.passed);
    assert_eq!(result.reasons.len(), 1);
    assert!(any(&result.reasons, "llm.apiKey"));
}

#[test]
fn reports_the_config_gate_as_not_evaluated_when_no_config_object_is_supplied() {
    let result = Gates::new().check(
        Some(r#"{"config":["llm.apiKey","vault.enabled"]}"#),
        None,
        None,
    );
    assert!(result.passed);
    assert!(result.reasons.is_empty());
    let list = unevaluated(&result);
    assert_eq!(list.len(), 1);
    assert!(list[0].contains("not evaluated"));
    assert!(list[0].contains("llm.apiKey"));
    assert!(list[0].contains("vault.enabled"));
    assert!(!list[0].contains("missing"));
}

#[test]
fn does_not_report_anything_unevaluated_when_a_config_object_was_supplied() {
    let result = Gates::new().check(
        Some(r#"{"config":["llm.apiKey"]}"#),
        Some(r#"{"llm":{"apiKey":"not-a-key"}}"#),
        None,
    );
    assert!(result.passed);
    assert!(unevaluated(&result).is_empty());
}

#[test]
fn handles_deeply_nested_config_paths() {
    let result = Gates::new().check(
        Some(r#"{"config":["a.b.c.d"]}"#),
        Some(r#"{"a":{"b":{"c":{"d":"found"}}}}"#),
        None,
    );
    assert!(result.passed);
}

#[test]
fn lists_all_failures_when_multiple_gate_types_fail() {
    let gates = Gates::new();
    gates.which.exit_code.set(1);
    let result = gates.check(
        Some(r#"{"bins":["missing-bin"],"env":["SKILL_COMBO_VAR"],"config":["missing.key"]}"#),
        Some("{}"),
        None,
    );
    assert!(!result.passed);
    assert_eq!(result.reasons.len(), 3);
    assert!(any(&result.reasons, "missing-bin"));
    assert!(any(&result.reasons, "SKILL_COMBO_VAR"));
    assert!(any(&result.reasons, "missing.key"));
}

#[test]
fn passes_when_all_requirement_types_are_satisfied() {
    let gates = Gates::new();
    gates.env.set("SKILL_ALL_MET", "value");
    let result = gates.check(
        Some(r#"{"bins":["node"],"env":["SKILL_ALL_MET"],"config":["llm.apiKey"]}"#),
        Some(r#"{"llm":{"apiKey":"not-a-key"}}"#),
        None,
    );
    assert!(result.passed);
    assert!(result.reasons.is_empty());
}

const DEP: &str = r#"{"skills":["dep-skill"]}"#;

#[test]
fn does_not_block_a_skill_dependency_when_active_skills_are_not_tracked() {
    assert!(Gates::new().check(Some(DEP), None, None).passed);
}

#[test]
fn reports_the_skill_gate_as_not_evaluated_when_active_skills_are_not_tracked() {
    let result = Gates::new().check(Some(r#"{"skills":["dep-skill","other-dep"]}"#), None, None);
    assert!(result.passed);
    assert!(result.reasons.is_empty());
    let list = unevaluated(&result);
    assert_eq!(list.len(), 1);
    assert!(list[0].contains("not evaluated"));
    assert!(list[0].contains("dep-skill"));
    assert!(list[0].contains("other-dep"));
    assert!(!list[0].contains("is not active"));
}

#[test]
fn reports_both_gates_as_unevaluated_when_neither_config_nor_active_skills_are_supplied() {
    let result = Gates::new().check(
        Some(r#"{"config":["llm.apiKey"],"skills":["dep-skill"]}"#),
        None,
        None,
    );
    assert!(result.passed);
    let list = unevaluated(&result);
    assert_eq!(list.len(), 2);
    assert!(any(&list, "llm.apiKey"));
    assert!(any(&list, "dep-skill"));
}

#[test]
fn reports_nothing_unevaluated_once_the_active_skill_set_is_tracked() {
    let gates = Gates::new();
    let met = gates.check(Some(DEP), None, Some(&["dep-skill"]));
    assert!(unevaluated(&met).is_empty());
    let unmet = gates.check(Some(DEP), None, Some(&[]));
    assert!(unevaluated(&unmet).is_empty());
    assert!(!unmet.passed);
}

#[test]
fn evaluates_an_empty_tracked_set_as_a_real_measurement_not_as_untracked() {
    let result = Gates::new().check(Some(DEP), None, Some(&[]));
    assert!(!result.passed);
    assert!(result.reasons[0].contains("dep-skill"));
}

#[test]
fn fails_a_skill_dependency_only_when_a_tracked_active_skill_set_lacks_it() {
    let result = Gates::new().check(Some(DEP), None, Some(&["other-skill"]));
    assert!(!result.passed);
    assert!(any(&result.reasons, "dep-skill"));
}

#[test]
fn passes_a_skill_dependency_present_in_the_tracked_active_skill_set() {
    let result = Gates::new().check(Some(DEP), None, Some(&["dep-skill"]));
    assert!(result.passed);
}
