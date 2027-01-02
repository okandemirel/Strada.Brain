//! `src/contracts.test.ts`: the contracts under docs/contracts/ are rules with teeth. Every
//! contract is well formed, every rule has a detector that exists and names its contract back,
//! the index and the AGENTS.md router point only at contracts that exist, and the number of
//! rules that gate is pinned. Each case gives its findings.
//!
//! The contracts name the original's detectors and producers, and are checked for those as the
//! original does; [`RUST_DETECTORS`] and [`RUST_PRODUCERS`] hold the same rules to the Rust
//! tree.

use std::collections::BTreeSet;
use std::path::Path;

use sb_js::json::{Value, parse};
use sb_js::jsre;

use super::under;
use crate::support::{Failure, Result, read_text, string_of, text, units};

/// Move these only in the same change that adds, retires or downgrades a rule.
pub const PINNED: Counts = Counts {
    contracts: 12,
    active: 12,
    rules: 13,
    error_rules: 13,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    pub contracts: usize,
    pub active: usize,
    pub rules: usize,
    pub error_rules: usize,
}

pub struct Contract {
    pub file: String,
    pub meta: Vec<(String, Value)>,
    pub body: String,
}

impl Contract {
    fn get(&self, key: &str) -> Option<&Value> {
        self.meta.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn string(&self, key: &str) -> Option<String> {
        match self.get(key) {
            Some(Value::String(s)) => Some(s.to_string_lossy()),
            _ => None,
        }
    }

    fn rules(&self) -> &[Value] {
        match self.get("rules") {
            Some(Value::Array(a)) => a,
            _ => &[],
        }
    }
}

/// `key: value` lines, a value continued on indented lines; JSON-looking values parsed as JSON.
pub fn parse_frontmatter(source: &str, file: &str) -> Result<(Vec<(String, Value)>, String)> {
    let source = units(&source.replace("\r\n", "\n"));
    let mut frontmatter = jsre::fixed(r"^---\n([\s\S]*?)\n---\n([\s\S]*)$", "");
    let Some(found) = frontmatter.exec(&source) else {
        return Err(Failure(format!("{file}: no frontmatter")));
    };
    let head = found.group(&source, 1).map(text).unwrap_or_default();
    let body = found.group(&source, 2).map(text).unwrap_or_default();
    let mut key_line = jsre::fixed(r"^([a-z_]+):\s*(.*)$", "");
    let mut continued = jsre::fixed(r"^\s+\S", "");
    let mut raw: Vec<(String, String)> = Vec::new();
    let mut current: Option<usize> = None;
    for line in head.split('\n') {
        let line16 = units(line);
        if let Some(m) = key_line.exec(&line16) {
            let key = m.group(&line16, 1).map(text).unwrap_or_default();
            let value = m.group(&line16, 2).map(text).unwrap_or_default();
            current = Some(match raw.iter().position(|(k, _)| *k == key) {
                Some(at) => {
                    if let Some((_, v)) = raw.get_mut(at) {
                        *v = value;
                    }
                    at
                }
                None => {
                    raw.push((key, value));
                    raw.len() - 1
                }
            });
        } else if let Some((_, value)) = current
            .filter(|_| continued.test(&line16))
            .and_then(|at| raw.get_mut(at))
        {
            value.push('\n');
            value.push_str(line);
        } else if !sb_js::trim(line).is_empty() {
            let quoted = sb_js::json::stringify(&Value::String(line.into())).unwrap_or_default();
            return Err(Failure(format!(
                "{file}: cannot read frontmatter line {quoted}"
            )));
        }
    }
    let mut meta = Vec::new();
    for (key, value) in raw {
        let value = sb_js::trim(&value);
        let value = if value.starts_with(['[', '{', '"']) {
            parse(value).map_err(|e| Failure(e.to_string()))?
        } else {
            Value::String(value.into())
        };
        meta.push((key, value));
    }
    Ok((meta, body))
}

pub fn load(repo: &Path) -> Result<Vec<Contract>> {
    let folder = repo.join("docs/contracts");
    let mut names: Vec<String> = std::fs::read_dir(&folder)
        .map_err(|e| crate::support::fs_failure(&e, "scandir", &folder))?
        .filter_map(std::result::Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".md") && n != "README.md")
        .collect();
    names.sort_by(|a, b| sb_js::cmp16(a, b));
    names
        .into_iter()
        .map(|file| {
            let (meta, body) = parse_frontmatter(&read_text(&folder.join(&file))?, &file)?;
            Ok(Contract { file, meta, body })
        })
        .collect()
}

fn property(value: &Value, key: &str) -> Option<Value> {
    value.get(key).cloned()
}

fn word(value: &Value, key: &str) -> String {
    string_of(property(value, key).as_ref())
}

/// "every contract has the fixed anatomy".
#[must_use]
pub fn anatomy(contracts: &[Contract]) -> Vec<String> {
    let ids: BTreeSet<String> = contracts.iter().map(|c| string_of(c.get("id"))).collect();
    let mut problems = Vec::new();
    for c in contracts {
        let file = &c.file;
        if c.string("id").as_deref() != Some(file.strip_suffix(".md").unwrap_or(file)) {
            problems.push(format!("{file}: id must equal the file name"));
        }
        if !matches!(c.string("status").as_deref(), Some("active" | "draft")) {
            problems.push(format!("{file}: status is active or draft"));
        }
        for k in ["scope", "read_trigger"] {
            if c.string(k).is_none_or(|v| sb_js::len16(&v) < 20) {
                problems.push(format!("{file}: {k} must say something"));
            }
        }
        if !matches!(c.get("keywords"), Some(Value::Array(a)) if !a.is_empty()) {
            problems.push(format!("{file}: keywords missing"));
        }
        if c.rules().is_empty() {
            problems.push(format!(
                "{file}: a contract without a rule is a note, not a contract"
            ));
        }
        for section in ["## Single producer", "## Caller rules", "## Don't"] {
            if !c.body.contains(&format!("\n{section}\n")) {
                problems.push(format!("{file}: missing section \"{section}\""));
            }
        }
        if let Some(Value::Array(related)) = c.get("related") {
            for r in related {
                let r = string_of(Some(r));
                if !ids.contains(&r) {
                    problems.push(format!("{file}: related contract \"{r}\" does not exist"));
                }
            }
        }
    }
    problems
}

/// "every rule is keyed by content, appears on its Don't line, and has a live detector that
/// names it back".
#[must_use]
pub fn rules_and_detectors(repo: &Path, contracts: &[Contract]) -> Vec<String> {
    let mut content_id = jsre::fixed(r"^[a-z][a-z0-9-]+$", "");
    let mut position_id = jsre::fixed(r"^dn-\d+$", "");
    let mut skips = jsre::fixed(r"\b(?:it|describe|test)\.(?:skip|only|todo)\(", "");
    let mut problems = Vec::new();
    for c in contracts {
        let file = &c.file;
        // `slice(-1)` when there is no such line: the last unit.
        let dont = match c.body.find("\n## Don't\n") {
            Some(at) => c.body.get(at..).unwrap_or_default().to_owned(),
            None => sb_js::slice16(&c.body, -1, None).into_owned(),
        };
        for rule in c.rules() {
            let id = word(rule, "id");
            let at = format!("{file}#{id}");
            let id16 = units(&id);
            if !content_id.test(&id16) || position_id.test(&id16) {
                problems.push(format!("{at}: id must be a content key, not a position"));
            }
            let severity = property(rule, "severity");
            let is =
                |s: &str| matches!(&severity, Some(Value::String(v)) if v.to_string_lossy() == s);
            if !is("error") && !is("warn") {
                problems.push(format!("{at}: severity is error or warn"));
            }
            if c.string("status").as_deref() == Some("draft") && is("error") {
                problems.push(format!("{at}: a draft contract cannot carry an error rule"));
            }
            if !property(rule, "text").is_some_and(|t| sb_js::json::truthy(&t)) {
                problems.push(format!("{at}: rule text missing"));
            }
            if !dont.contains(&format!("{{#{id}}}")) {
                problems.push(format!("{at}: no \"{{#{id}}}\" on a Don't line"));
            }
            let detector = property(rule, "detector");
            let kind = detector.as_ref().and_then(|d| property(d, "kind"));
            if !matches!(&kind, Some(Value::String(k)) if k.to_string_lossy() == "vitest") {
                problems.push(format!(
                    "{at}: no detector (a rule without one is prose, and prose is not enforced)"
                ));
                continue;
            }
            let named = detector.map(|d| word(&d, "file")).unwrap_or_default();
            let path = under(repo, &[&named]);
            if !path.exists() {
                problems.push(format!("{at}: detector {named} does not exist"));
                continue;
            }
            let source = read_text(&path).unwrap_or_default();
            if !source.contains(&format!("docs/contracts/{file}")) {
                problems.push(format!("{at}: {named} does not name docs/contracts/{file}"));
            }
            if skips.test(&units(&source)) {
                problems.push(format!("{at}: {named} skips, focuses or defers a test"));
            }
        }
    }
    problems
}

fn detectors_of(c: &Contract) -> impl Iterator<Item = (String, String)> + '_ {
    c.rules().iter().filter_map(|rule| {
        let detector = property(rule, "detector")?;
        matches!(&property(&detector, "kind"), Some(Value::String(k)) if k.to_string_lossy() == "vitest")
            .then(|| (word(rule, "id"), word(&detector, "file")))
    })
}

/// "every rule's detector is one the gates run (DETECTORS in scripts/ci/gates.mjs)".
pub fn detectors_the_gates_run(repo: &Path, contracts: &[Contract]) -> Result<Vec<String>> {
    let gates = units(&read_text(&repo.join("scripts/ci/gates.mjs"))?);
    let mut list = jsre::fixed(r"export const DETECTORS = \[([\s\S]*?)\];", "");
    let Some(found) = list.exec(&gates) else {
        return Err(Failure("scripts/ci/gates.mjs exports DETECTORS".to_owned()));
    };
    let inner = found.group(&gates, 1).unwrap_or_default();
    let quoted = jsre::fixed(r#""([^"]+)""#, "g");
    let detectors: BTreeSet<String> = jsre::match_all(inner, &quoted)
        .map_err(|e| Failure(e.to_string()))?
        .iter()
        .filter_map(|m| m.group(inner, 1).map(text))
        .collect();
    Ok(contracts
        .iter()
        .flat_map(|c| {
            detectors_of(c)
                .filter(|(_, file)| !detectors.contains(file))
                .map(|(id, file)| format!("{}#{id}: {file} is not in DETECTORS", c.file))
        })
        .collect())
}

fn producer(c: &Contract) -> Option<(String, Vec<String>)> {
    let producer = c.get("single_producer")?;
    if !sb_js::json::truthy(producer) {
        return None;
    }
    let exports = match &property(producer, "exports") {
        Some(Value::Array(a)) => a.iter().map(|n| string_of(Some(n))).collect(),
        _ => Vec::new(),
    };
    Some((word(producer, "file"), exports))
}

/// "every declared single producer exists and exports what it promises".
#[must_use]
pub fn producers(repo: &Path, contracts: &[Contract]) -> Vec<String> {
    let mut problems = Vec::new();
    for c in contracts {
        let file = &c.file;
        let Some((named, exports)) = producer(c) else {
            continue;
        };
        let path = under(repo, &[&named]);
        if !path.exists() {
            problems.push(format!("{file}: producer {named} does not exist"));
            continue;
        }
        let source = units(&read_text(&path).unwrap_or_default());
        for name in exports {
            let exported = format!(r"export\s+(?:async\s+)?(?:function|const|class)\s+{name}\b");
            if !jsre::fixed(&exported, "").test(&source) {
                problems.push(format!("{file}: {named} does not export {name}"));
            }
        }
    }
    problems
}

/// "the index lists every contract and nothing else": the index's names and the files.
pub fn index(repo: &Path, contracts: &[Contract]) -> Result<(Vec<String>, Vec<String>)> {
    let index = units(&read_text(&repo.join("docs/contracts/README.md"))?);
    let link = jsre::fixed(r"\]\(([a-z0-9-]+\.md)\)", "g");
    let linked: BTreeSet<String> = jsre::match_all(&index, &link)
        .map_err(|e| Failure(e.to_string()))?
        .iter()
        .filter_map(|m| m.group(&index, 1).map(text))
        .collect();
    let mut linked: Vec<String> = linked.into_iter().collect();
    linked.sort_by(|a, b| sb_js::cmp16(a, b));
    Ok((linked, contracts.iter().map(|c| c.file.clone()).collect()))
}

/// "the AGENTS.md router points at the index and only at contracts that exist".
pub fn router(repo: &Path) -> Result<Vec<String>> {
    let router = read_text(&repo.join("AGENTS.md"))?;
    let mut problems = Vec::new();
    if !router.contains("docs/contracts/README.md") {
        problems.push("AGENTS.md does not name docs/contracts/README.md".to_owned());
    }
    let router = units(&router);
    let link = jsre::fixed(r"docs\/contracts\/([a-z0-9-]+\.md)", "g");
    for m in jsre::match_all(&router, &link).map_err(|e| Failure(e.to_string()))? {
        let named = m.group(&router, 1).map(text).unwrap_or_default();
        if named != "README.md" && !under(repo, &["docs", "contracts", &named]).exists() {
            problems.push(named);
        }
    }
    Ok(problems)
}

/// "the number of rules that gate is pinned".
#[must_use]
pub fn counts(contracts: &[Contract]) -> Counts {
    let rules: Vec<&Value> = contracts.iter().flat_map(Contract::rules).collect();
    Counts {
        contracts: contracts.len(),
        active: contracts
            .iter()
            .filter(|c| c.string("status").as_deref() == Some("active"))
            .count(),
        rules: rules.len(),
        error_rules: rules
            .iter()
            .filter(|r| matches!(&property(r, "severity"), Some(Value::String(s)) if s.to_string_lossy() == "error"))
            .count(),
    }
}

/// The Rust test that detects each rule.
pub const RUST_DETECTORS: [(&str, Option<&str>); 13] = [
    (
        "no-runtime-entry-in-checkout",
        Some("rust/xtask/tests/clean_checkout_test.rs"),
    ),
    (
        "dist-reader-says-so",
        Some("rust/xtask/tests/rust_contract_rules_test.rs"),
    ),
    (
        "no-bare-require",
        Some("rust/xtask/tests/no_require_in_esm_test.rs"),
    ),
    (
        "no-file-grows-past-the-limit",
        Some("rust/xtask/tests/file_size_ratchet_test.rs"),
    ),
    (
        "fix-has-a-red-test",
        Some("rust/xtask/tests/fix_guarded_test.rs"),
    ),
    (
        "every-gate-has-an-asker",
        Some("rust/crates/sb-goals/tests/gate_askers_test.rs"),
    ),
    (
        "governed-change-says-why",
        Some("rust/xtask/tests/governance_test.rs"),
    ),
    (
        "no-hand-rolled-containment",
        Some("rust/xtask/tests/path_containment_ratchet_test.rs"),
    ),
    (
        "direct-provider-call-is-billed",
        Some("rust/crates/sb-budget/tests/billed_call_tripwire_test.rs"),
    ),
    (
        "no-provider-key-literal",
        Some("rust/xtask/tests/provider_key_literals_test.rs"),
    ),
    (
        "no-test-bent-to-green",
        Some("rust/xtask/tests/test_integrity_test.rs"),
    ),
    (
        "no-new-wall-clock-bound",
        Some("rust/xtask/tests/wall_clock_assertions_test.rs"),
    ),
    (
        "repo-scan-carries-its-limit",
        Some("rust/xtask/tests/rust_contract_rules_test.rs"),
    ),
];

/// Contract, Rust file, the names it exports there.
pub const RUST_PRODUCERS: [(&str, &str, &[&str]); 7] = [
    (
        "clean-checkout.md",
        "rust/crates/sb-log/src/runtime_paths.rs",
        &["resolve_runtime_paths", "resolve_strada_home"],
    ),
    (
        "dist-readers.md",
        "rust/xtask/src/dist_build.rs",
        &["READS_BUILD", "tests_that_read_build"],
    ),
    (
        "fix-needs-a-red-test.md",
        "rust/xtask/src/fix_guarded.rs",
        &["plan_fix_commit", "judge", "classify_path"],
    ),
    (
        "path-containment.md",
        "rust/crates/sb-rt/src/common/path_containment.rs",
        &["is_at_or_inside", "is_strictly_inside"],
    ),
    (
        "provider-call-billing.md",
        "rust/crates/sb-budget/src/agents/providers/billed_call.rs",
        &[
            "billed_chat",
            "billed_stream_or_chat_text",
            "install_provider_usage_ledger",
        ],
    ),
    (
        "provider-key-literals.md",
        "rust/crates/sb-testkit/src/tests/helpers/fake_key.rs",
        &["fake_key"],
    ),
    (
        "wall-clock-assertions.md",
        "rust/xtask/src/gates.rs",
        &["DETECTORS"],
    ),
];

/// The rules and producers held to the Rust tree: each rule has its line, each Rust detector
/// exists, names its contract and ignores no test, and each producer exports what it promises.
#[must_use]
pub fn rust_tree(repo: &Path, contracts: &[Contract]) -> Vec<String> {
    let mut ignored = jsre::fixed(r"#\[\s*ignore\b", "");
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for c in contracts {
        let file = &c.file;
        for rule in c.rules() {
            let id = word(rule, "id");
            seen.insert(id.clone());
            let Some((_, detector)) = RUST_DETECTORS.iter().find(|(r, _)| *r == id) else {
                problems.push(format!("{file}#{id}: no Rust detector listed"));
                continue;
            };
            let Some(detector) = detector else { continue };
            let Ok(source) = read_text(&repo.join(detector)) else {
                problems.push(format!("{file}#{id}: detector {detector} does not exist"));
                continue;
            };
            if !source.contains(&format!("docs/contracts/{file}")) {
                problems.push(format!(
                    "{file}#{id}: {detector} does not name docs/contracts/{file}"
                ));
            }
            if ignored.test(&units(&source)) {
                problems.push(format!("{file}#{id}: {detector} ignores a test"));
            }
        }
        if let (Some(_), true) = (producer(c), !RUST_PRODUCERS.iter().any(|p| p.0 == file)) {
            problems.push(format!("{file}: no Rust producer listed"));
        }
    }
    for (rule, _) in RUST_DETECTORS {
        if !seen.contains(rule) {
            problems.push(format!(
                "{rule}: listed in RUST_DETECTORS, but no contract has it"
            ));
        }
    }
    for (contract, named, exports) in RUST_PRODUCERS {
        let Ok(source) = read_text(&repo.join(named)) else {
            problems.push(format!("{contract}: producer {named} does not exist"));
            continue;
        };
        for name in exports {
            let exported =
                format!(r"pub(?:\([a-z]+\))?\s+(?:async\s+)?(?:fn|const|static|struct)\s+{name}\b");
            if !jsre::fixed(&exported, "").test(&units(&source)) {
                problems.push(format!("{contract}: {named} does not export {name}"));
            }
        }
    }
    problems
}
