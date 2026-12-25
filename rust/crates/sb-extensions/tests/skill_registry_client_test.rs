//! `src/skills/skill-registry-client.test.ts`. The original mocks `node:fs` and `fetch`; here the
//! cache is a real file in a sandbox and the network is a stand-in.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use common::Sandbox;
use sb_extensions::skills::skill_registry_client::{
    FetchResponse, RegistryFetch, fetch_registry, search_registry,
};
use sb_js::json::{self, Value};
use sb_rt::Task;

const SAMPLE: &str = r#"{
  "version": 1,
  "skills": {
    "unity-shader": {
      "repo": "https://github.com/example/unity-shader",
      "description": "Shader generation for Unity",
      "tags": ["unity", "shader", "graphics"],
      "version": "1.0.0"
    },
    "code-review": {
      "repo": "https://github.com/example/code-review",
      "description": "Automated code review tool",
      "tags": ["review", "quality"],
      "version": "2.1.0"
    },
    "docker-deploy": {
      "repo": "https://github.com/example/docker-deploy",
      "description": "Deploy containers via Docker",
      "tags": ["docker", "deploy", "devops"],
      "version": "0.5.0"
    }
  }
}"#;

/// The names found, in order.
fn search(query: &str) -> Vec<String> {
    let registry = json::parse(SAMPLE).unwrap();
    search_registry(&registry, query)
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

#[test]
fn should_find_by_name_substring() {
    assert_eq!(search("shader"), ["unity-shader"]);
}

#[test]
fn should_find_by_tag() {
    assert_eq!(search("devops"), ["docker-deploy"]);
}

#[test]
fn should_find_by_description() {
    assert_eq!(search("automated"), ["code-review"]);
}

#[test]
fn should_be_case_insensitive() {
    assert_eq!(search("DOCKER"), ["docker-deploy"]);
}

#[test]
fn should_return_empty_for_no_match() {
    assert!(search("nonexistent-xyz").is_empty());
}

#[test]
fn should_return_multiple_matches() {
    let results = search("unity");
    assert!(!results.is_empty());
    assert_eq!(results[0], "unity-shader");
}

/// A network that is down, counting who asked.
#[derive(Default)]
struct Down {
    asked: Cell<u32>,
}

impl RegistryFetch for Down {
    fn fetch(&self, _url: &str, _timeout_ms: f64) -> Task<Result<FetchResponse, String>> {
        self.asked.set(self.asked.get() + 1);
        let task = Task::pending();
        task.settle(Err("Network error".to_owned()));
        task
    }
}

fn sandbox() -> Sandbox {
    Sandbox::new(&json::parse("[]").unwrap())
}

/// The cache, last written `age` ago.
fn cache(s: &Sandbox, age: Duration) {
    std::fs::create_dir_all(format!("{}/home", s.t)).unwrap();
    let path = format!("{}/home/skill-registry.json", s.t);
    std::fs::write(&path, SAMPLE).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
}

fn fetch(s: &Sandbox, down: Rc<Down>, force: bool) -> Value {
    let world = s.world.clone();
    sb_rt::run(async move { fetch_registry(world, down, force).await }).unwrap()
}

fn shape(registry: &Value) -> (Value, usize) {
    let skills = registry.get("skills").and_then(Value::as_object).unwrap();
    (registry.get("version").cloned().unwrap(), skills.len())
}

#[test]
fn should_return_cached_data_when_cache_is_fresh() {
    let s = sandbox();
    cache(&s, Duration::from_secs(1));
    let down = Rc::new(Down::default());
    let result = fetch(&s, down.clone(), false);
    assert_eq!(shape(&result), (Value::Number(1.0), 3));
    assert_eq!(down.asked.get(), 0);
}

#[test]
fn should_return_empty_registry_on_network_failure_with_no_cache() {
    let s = sandbox();
    let down = Rc::new(Down::default());
    let result = fetch(&s, down.clone(), true);
    assert_eq!(shape(&result), (Value::Number(0.0), 0));
    assert_eq!(down.asked.get(), 1);
}

#[test]
fn should_fallback_to_stale_cache_on_network_failure() {
    let s = sandbox();
    cache(&s, Duration::from_secs(2 * 60 * 60));
    let down = Rc::new(Down::default());
    let result = fetch(&s, down.clone(), true);
    assert_eq!(shape(&result), (Value::Number(1.0), 3));
    assert_eq!(down.asked.get(), 1);
}
