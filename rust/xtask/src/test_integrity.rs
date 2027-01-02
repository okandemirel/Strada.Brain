//! `scripts/ci/check-test-integrity.mjs`: no commit bends a test to green without saying so.

use std::path::Path;

use sb_js::json::Value;
use sb_js::jsre::RegExp;

use crate::rust_reader;
use crate::support::{
    Ctx, Env, Result, arg_value, count, git, matches, re, split, text, try_git, units,
};

pub const TRAILER: &str = r"^Test-Weakened:[ \t]*\S.{9,}$";
pub const GOVERNANCE_TRAILER: &str = r"^Governance-Change:[ \t]*\S.{9,}$";
/// A trailer line, `Token: value`, or an indented continuation of the one above.
const TRAILER_LINE: &str = r"^(?:[A-Za-z0-9-]+:[ \t]|[ \t]+\S)";
const TEST_PATH: &str = r"\.(?:test|spec)\.[cm]?[jt]sx?$";
/// Not source: a change here does not justify rewriting an assertion.
const NOT_SOURCE: &str = r"(?:^docs\/|\.md$)";
const COMMENT_LINE: &str = r"^\s*(?:\/\/|\*|\/\*)";
/// `it(`, `test(`, `it.each([...])(`, `test.skipIf(cond)(` — one per case.
const CASE: &str = r"(?<![\w$.])(?:it|test)(?:\.\w+(?:\((?:[^()]|\([^()]*\))*\))?)*\s*\(";
const ASSERTION: &str = r"(?<![\w$.])(?:expect|assert)(?:\.\w+)?\s*\(";
const SKIP: &str = r"(?<![\w$.])(?:it|test|describe|suite)\.(?:skip|todo|fails|only|skipIf|runIf)\b|(?<![\w$.])x(?:it|test|describe)\s*\(";
/// A commented-out case or assertion: code shapes only, not prose.
const COMMENTED_TEST: &str = r#"^\s*(?:\/\/|\*|\/\*)\s*(?:(?:it|test|describe)(?:\.\w+(?:\([^)]*\))?)*\(\s*['"`]|(?:expect|assert)(?:\.\w+)?\()"#;
/// The files that enforce the rules (docs/contracts/governance.md).
const GOVERNED: [&str; 9] = [
    r"^scripts\/ci\/check-test-integrity\.mjs$",
    r"^scripts\/ci\/check-fix-guarded\.mjs$",
    r"^scripts\/git-hooks\/",
    r"^scripts\/install-git-hooks\.mjs$",
    r"^\.github\/workflows\/",
    r"^docs\/contracts\/(?!README\.md$)[^/]+\.md$",
    r"^src\/contracts\.test\.ts$",
    r"^scripts\/repo-map-doctor\.mjs$",
    // The Rust gates, less their port records.
    r"^rust\/xtask\/(?!RECORD[^/]*\.md$)",
];

/// The message's trailer block, as git reads one: its last paragraph, when that is not the subject
/// and every line of it is a trailer; otherwise "".
#[must_use]
pub fn trailer_block(message: &str) -> String {
    let normal = sb_js::jsre::replace(&units(message), &mut re(r"\r\n?", "g"), &units("\n"));
    let normal = text(&normal);
    let paragraphs = split(&re(r"\n[ \t]*\n", ""), sb_js::trim(&normal));
    let [_, .., last] = paragraphs.as_slice() else {
        return String::new();
    };
    let lines: Vec<&str> = last.split('\n').collect();
    let mut line = re(TRAILER_LINE, "");
    let first = lines.first().copied().unwrap_or_default();
    if matches(&mut re("^[A-Za-z0-9-]+:", ""), first) && lines.iter().all(|l| matches(&mut line, l))
    {
        last.clone()
    } else {
        String::new()
    }
}

#[must_use]
pub fn is_test_path(path: &str) -> bool {
    matches(&mut re(TEST_PATH, ""), path)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub cases: usize,
    pub assertions: usize,
    pub skips: usize,
    pub commented: usize,
}

/// Counts in a test file's text. Comment lines count only as commented-out tests.
#[must_use]
pub fn measure_test_text(file: &str) -> Counts {
    let mut commented = re(COMMENTED_TEST, "");
    let mut comment = re(COMMENT_LINE, "");
    let (case, assertion, skip) = (re(CASE, "g"), re(ASSERTION, "g"), re(SKIP, "g"));
    let mut m = Counts::default();
    for line in file.split('\n') {
        if matches(&mut commented, line) {
            m.commented += 1;
        }
        if matches(&mut comment, line) {
            continue;
        }
        m.cases += count(&case, line);
        m.assertions += count(&assertion, line);
        m.skips += count(&skip, line);
    }
    m
}

/// Removed lines in a unified diff that held an assertion.
#[must_use]
pub fn removed_assertion_lines(diff: &str) -> usize {
    let mut comment = re(COMMENT_LINE, "");
    let mut assertion = re(ASSERTION, "");
    diff.split('\n')
        .filter(|line| !line.starts_with("---"))
        .filter_map(|line| line.strip_prefix('-'))
        .filter(|body| !matches(&mut comment, body) && matches(&mut assertion, body))
        .count()
}

#[derive(Clone, Debug)]
pub struct FileChange {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub removed_assertions: usize,
}

/// Every way a commit weakens its test files, as sentences.
#[must_use]
pub fn find_weakening(files: &[FileChange], source_changed: bool) -> Vec<String> {
    let mut found = Vec::new();
    for f in files {
        let measure = |text: &str| {
            if rust_reader::is_rust(&f.path) {
                rust_reader::measure(&f.path, text)
            } else {
                measure_test_text(text)
            }
        };
        let b = f.before.as_deref().map(measure);
        let Some(a) = f.after.as_deref().map(measure) else {
            if let Some(b) = b
                && (b.cases > 0 || b.assertions > 0)
            {
                found.push(format!(
                    "{}: test file deleted ({} cases, {} assertions)",
                    f.path, b.cases, b.assertions
                ));
            }
            continue;
        };
        let base = b.unwrap_or_default();
        let path = &f.path;
        if a.cases < base.cases {
            found.push(format!(
                "{path}: {} test case(s) removed",
                base.cases - a.cases
            ));
        }
        if a.assertions < base.assertions {
            found.push(format!(
                "{path}: {} assertion(s) removed",
                base.assertions - a.assertions
            ));
        }
        if a.skips > base.skips {
            found.push(format!(
                "{path}: {} skip/only/todo marker(s) added",
                a.skips - base.skips
            ));
        }
        if a.commented > base.commented {
            found.push(format!(
                "{path}: {} commented-out test or assertion line(s) added",
                a.commented - base.commented
            ));
        }
        if b.is_some() && !source_changed && f.removed_assertions > 0 {
            found.push(format!(
                "{path}: {} existing assertion line(s) rewritten in a commit that changes no source",
                f.removed_assertions
            ));
        }
    }
    found
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Record,
    Number,
    /// A `const` of a Rust file: a number, a list of pairs or a struct literal.
    Rust,
}

/// Which way is looser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug)]
pub struct Pin {
    pub file: &'static str,
    pub name: &'static str,
    pub shape: Shape,
    pub direction: Direction,
}

const fn pin(file: &'static str, name: &'static str, shape: Shape, direction: Direction) -> Pin {
    Pin {
        file,
        name,
        shape,
        direction,
    }
}

pub const PINS: [Pin; 14] = [
    pin(
        "src/path-containment-ratchet.test.ts",
        "BASELINE",
        Shape::Record,
        Direction::Up,
    ),
    pin(
        "src/test-integrity.test.ts",
        "SKIP_BASELINE",
        Shape::Record,
        Direction::Up,
    ),
    pin(
        "src/goals/gate-askers.test.ts",
        "PINNED_NONE",
        Shape::Number,
        Direction::Up,
    ),
    pin(
        "src/contracts.test.ts",
        "PINNED",
        Shape::Record,
        Direction::Down,
    ),
    pin(
        "src/file-size-ratchet.test.ts",
        "SIZE_BASELINE",
        Shape::Record,
        Direction::Up,
    ),
    pin(
        "src/tests/wall-clock-assertions.test.ts",
        "WALL_CLOCK_BASELINE",
        Shape::Record,
        Direction::Up,
    ),
    pin(
        "src/tests/wall-clock-assertions.test.ts",
        "WALL_CLOCK_FROZEN_MARKS",
        Shape::Record,
        Direction::Up,
    ),
    pin(
        "rust/xtask/src/ratchets/size_baseline.rs",
        "SIZE_BASELINE",
        Shape::Rust,
        Direction::Up,
    ),
    pin(
        "rust/xtask/src/ratchets/containment_baseline.rs",
        "BASELINE",
        Shape::Rust,
        Direction::Up,
    ),
    pin(
        "rust/xtask/tests/rust_skip_ratchet_test.rs",
        "SKIP_BASELINE",
        Shape::Rust,
        Direction::Up,
    ),
    pin(
        "rust/crates/sb-goals/tests/gate_askers_test.rs",
        "PINNED_NONE",
        Shape::Rust,
        Direction::Up,
    ),
    pin(
        "rust/xtask/src/ratchets/contracts.rs",
        "PINNED",
        Shape::Rust,
        Direction::Down,
    ),
    pin(
        "rust/xtask/tests/wall_clock_assertions_test.rs",
        "WALL_CLOCK_BASELINE",
        Shape::Rust,
        Direction::Up,
    ),
    pin(
        "rust/xtask/tests/wall_clock_assertions_test.rs",
        "WALL_CLOCK_FROZEN_MARKS",
        Shape::Rust,
        Direction::Up,
    ),
];

/// The Rust tree's size pin.
#[must_use]
pub fn rust_size_pin() -> Pin {
    pin(
        "rust/xtask/src/ratchets/size_baseline.rs",
        "SIZE_BASELINE",
        Shape::Rust,
        Direction::Up,
    )
}

/// The pin the size layer reads.
#[must_use]
pub fn size_pin() -> Pin {
    pin(
        "src/file-size-ratchet.test.ts",
        "SIZE_BASELINE",
        Shape::Record,
        Direction::Up,
    )
}

#[derive(Clone, Debug, PartialEq)]
pub enum PinValue {
    Number(f64),
    /// In the object's property order.
    Record(Vec<(String, f64)>),
}

/// The names an object inherits: read as a property they are there, and compare as no number.
fn inherited(key: &str) -> bool {
    [
        "__defineGetter__",
        "__defineSetter__",
        "__lookupGetter__",
        "__lookupSetter__",
        "__proto__",
        "constructor",
        "hasOwnProperty",
        "isPrototypeOf",
        "propertyIsEnumerable",
        "toLocaleString",
        "toString",
        "valueOf",
    ]
    .contains(&key)
}

/// `record[key]`: `None` is undefined.
fn read(record: &[(String, f64)], key: &str) -> Option<f64> {
    record
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| *v)
        .or_else(|| inherited(key).then_some(f64::NAN))
}

fn number(digits: &[u16]) -> f64 {
    text(digits).parse().unwrap_or(f64::NAN)
}

/// A pin's value in a file's text, `None` when absent.
#[must_use]
pub fn read_pin(file: Option<&str>, pin: &Pin) -> Option<PinValue> {
    if pin.shape == Shape::Rust {
        return rust_reader::read_const(file?, pin.name);
    }
    let file = units(file?);
    let name = pin.name;
    if pin.shape == Shape::Number {
        let mut expression = re(&format!(r"const {name}\s*(?::[^=]+)?=\s*(\d+)\s*;"), "");
        let m = expression.exec(&file)?;
        return Some(PinValue::Number(number(m.group(&file, 1)?)));
    }
    let mut expression = re(&format!(r"const {name}\b[^=]*=\s*\{{([\s\S]*?)\}}"), "");
    let m = expression.exec(&file)?;
    let body = m.group(&file, 1)?.to_vec();
    let entry = re(r#"["']?([\w./-]+)["']?\s*:\s*(\d+)"#, "g");
    let mut object = sb_js::json::Object::new();
    for m in sb_js::jsre::match_all(&body, &entry).unwrap_or_default() {
        let (Some(key), Some(value)) = (m.group(&body, 1), m.group(&body, 2)) else {
            continue;
        };
        let key = text(key);
        // Assigning a number to `__proto__` does nothing.
        if key != "__proto__" {
            object.insert(key.as_str(), Value::Number(number(value)));
        }
    }
    Some(PinValue::Record(
        object
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.as_number().unwrap_or(f64::NAN)))
            .collect(),
    ))
}

fn show(n: f64) -> String {
    sb_js::number::number_to_string(n)
}

/// Every way `after` is looser than `before` for one pin, as sentences.
#[must_use]
pub fn pin_loosening(
    pin: &Pin,
    before: Option<&PinValue>,
    after: Option<&PinValue>,
) -> Vec<String> {
    let location = format!("{} {}", pin.file, pin.name);
    let Some(before) = before else {
        return Vec::new(); // a pin's first appearance tightens
    };
    let Some(after) = after else {
        return vec![format!("{location} removed")];
    };
    let up = pin.direction == Direction::Up;
    let looser = |from: f64, to: f64| if up { to > from } else { to < from };
    let (before, after) = match (before, after) {
        (PinValue::Number(b), PinValue::Number(a)) => {
            return if looser(*b, *a) {
                vec![format!("{location} {} -> {}", show(*b), show(*a))]
            } else {
                Vec::new()
            };
        }
        (PinValue::Record(b), PinValue::Record(a)) => (b, a),
        // One pin has one shape.
        _ => return Vec::new(),
    };
    let mut keys: Vec<&str> = before.iter().map(|(k, _)| k.as_str()).collect();
    for (k, _) in after {
        if !keys.contains(&k.as_str()) {
            keys.push(k);
        }
    }
    let mut found = Vec::new();
    for key in keys {
        let (from, to) = (read(before, key), read(after, key));
        if up {
            match (from, to) {
                (None, to) => {
                    let to = to.map_or_else(|| "undefined".to_owned(), show);
                    found.push(format!("{location} gained {key} ({to})"));
                }
                (Some(from), Some(to)) if to > from => {
                    found.push(format!("{location} {key} {} -> {}", show(from), show(to)));
                }
                _ => {}
            }
        } else if let Some(from) = from
            && to.is_none_or(|to| looser(from, to))
        {
            let to = to.map_or_else(|| "gone".to_owned(), show);
            found.push(format!("{location} {key} {} -> {to}", show(from)));
        }
    }
    found
}

#[must_use]
pub fn governed_changes(paths: &[String]) -> Vec<String> {
    let mut governed: Vec<RegExp> = GOVERNED.iter().map(|g| re(g, "")).collect();
    paths
        .iter()
        .filter(|p| governed.iter_mut().any(|g| matches(g, p)))
        .cloned()
        .collect()
}

#[derive(Clone, Debug)]
pub struct PinPair {
    pub pin: Pin,
    pub before: Option<PinValue>,
    pub after: Option<PinValue>,
}

#[derive(Clone, Debug)]
pub struct CommitInput {
    pub message: String,
    pub files: Vec<FileChange>,
    pub source_changed: bool,
    pub pins: Vec<PinPair>,
    pub changed_paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Judgement {
    pub findings: Vec<String>,
    pub justification: Option<String>,
    pub governed: Vec<String>,
    pub governance_reason: Option<String>,
}

/// The first line of the block that the trailer's expression (with the m flag) finds.
pub(crate) fn trailer(expression: &str, block: &str) -> Option<String> {
    let block = units(block);
    let m = re(expression, "m").exec(&block)?;
    Some(text(m.as_slice(&block)))
}

#[must_use]
pub fn judge_commit(input: &CommitInput) -> Judgement {
    let mut findings = find_weakening(&input.files, input.source_changed);
    for p in &input.pins {
        findings.extend(pin_loosening(&p.pin, p.before.as_ref(), p.after.as_ref()));
    }
    let block = trailer_block(&input.message);
    Judgement {
        findings,
        justification: trailer(TRAILER, &block),
        governed: governed_changes(&input.changed_paths),
        governance_reason: trailer(GOVERNANCE_TRAILER, &block),
    }
}

/* ---- file size: a baselined file never grows ---------------------------- */

/// Lines as src/file-size-ratchet.test.ts counts them.
#[must_use]
pub fn count_lines(file: &str) -> usize {
    file.split('\n').count() - 1
}

/// Baselined files that end the range longer than they began it: `(file, from, to)`.
pub fn baseline_growth(
    baseline: Option<&PinValue>,
    before: impl Fn(&str) -> Option<String>,
    after: impl Fn(&str) -> Option<String>,
) -> Vec<(String, usize, usize)> {
    let Some(PinValue::Record(baseline)) = baseline else {
        return Vec::new();
    };
    let mut grown = Vec::new();
    for (file, _) in baseline {
        let (from, to) = (before(file), after(file));
        let (Some(from), Some(to)) = (from, to) else {
            continue;
        };
        if count_lines(&to) > count_lines(&from) {
            grown.push((file.clone(), count_lines(&from), count_lines(&to)));
        }
    }
    grown
}

/* ---- git wiring --------------------------------------------------------- */

struct Repo<'a> {
    cwd: &'a Path,
    env: &'a Env,
}

impl Repo<'_> {
    fn git(&self, args: &[&str]) -> Result<String> {
        git(self.cwd, self.env, args)
    }

    fn try_git(&self, args: &[&str]) -> Option<String> {
        try_git(self.cwd, self.env, args)
    }

    fn show_at(&self, rev: &str, file: &str) -> Option<String> {
        self.try_git(&["show", &format!("{rev}:{file}")])
    }

    fn is_commit(&self, rev: &str) -> bool {
        !rev.is_empty()
            && !rev.bytes().all(|b| b == b'0')
            && self
                .try_git(&["cat-file", "-e", &format!("{rev}^{{commit}}")])
                .is_some()
    }

    /// Walks the base back over commits CI skipped (`[skip ci]`), except version bumps.
    fn walk_back_skipped(&self, base: String) -> String {
        let mut current = base;
        for _ in 0..50 {
            let Some(message) = self.try_git(&["log", "-1", "--format=%B", &current]) else {
                return current;
            };
            if !message.contains("[skip ci]") || message.starts_with("chore: bump version") {
                return current;
            }
            let Some(parent) = self.try_git(&["rev-parse", &format!("{current}^")]) else {
                return current;
            };
            current = sb_js::trim(&parent).to_owned();
        }
        current
    }

    fn commit_input(&self, sha: &str) -> Result<Option<CommitInput>> {
        let parent = self
            .try_git(&["rev-parse", &format!("{sha}^")])
            .map(|p| sb_js::trim(&p).to_owned())
            .filter(|p| !p.is_empty());
        let Some(parent) = parent else {
            return Ok(None); // the root commit has nothing to weaken
        };
        let message = self.git(&["log", "-1", "--format=%B", sha])?;
        let status = self.git(&["diff", "--name-status", "-M", &parent, sha])?;
        let status = sb_js::trim(&status);
        let mut files = Vec::new();
        let mut changed_paths = Vec::new();
        let mut source_changed = false;
        let mut not_source = re(NOT_SOURCE, "");
        for row in status.split('\n').filter(|_| !status.is_empty()) {
            let mut fields = row.split('\t');
            let code = fields.next().unwrap_or_default();
            let first = fields.next().unwrap_or_default();
            let second = fields.next().unwrap_or_default();
            let renamed = code.starts_with('R') || code.starts_with('C');
            let old_path = first;
            let new_path = if renamed { second } else { first };
            changed_paths.push(new_path.to_owned());
            if new_path != old_path {
                changed_paths.push(old_path.to_owned());
            }
            let rust = rust_reader::is_rust(new_path) || rust_reader::is_rust(old_path);
            if !(rust || is_test_path(new_path) || is_test_path(old_path)) {
                if !matches(&mut not_source, new_path) {
                    source_changed = true;
                }
                continue;
            }
            let before = if code.starts_with('A') || code.starts_with('C') {
                None
            } else {
                self.show_at(&parent, old_path)
            };
            let after = if code.starts_with('D') {
                None
            } else {
                self.show_at(sha, new_path)
            };
            if rust && !(is_test_path(new_path) || is_test_path(old_path)) {
                let (holds_tests, product_changed) =
                    rust_sides((old_path, before.as_deref()), (new_path, after.as_deref()));
                source_changed |= product_changed;
                if holds_tests {
                    let removed_assertions = match (&before, &after) {
                        (Some(b), Some(a)) => rust_reader::rewritten_assertions(new_path, b, a),
                        _ => 0,
                    };
                    files.push(FileChange {
                        path: new_path.to_owned(),
                        before,
                        after,
                        removed_assertions,
                    });
                }
                continue;
            }
            let both = before.as_ref().is_some_and(|s| !s.is_empty())
                && after.as_ref().is_some_and(|s| !s.is_empty());
            let diff = if both {
                self.git(&[
                    "diff",
                    "--unified=0",
                    "-M",
                    &parent,
                    sha,
                    "--",
                    old_path,
                    new_path,
                ])?
            } else {
                String::new()
            };
            files.push(FileChange {
                path: new_path.to_owned(),
                before,
                after,
                removed_assertions: removed_assertion_lines(&diff),
            });
        }
        let pins = PINS
            .iter()
            .map(|pin| PinPair {
                pin: *pin,
                before: read_pin(self.show_at(&parent, pin.file).as_deref(), pin),
                after: read_pin(self.show_at(sha, pin.file).as_deref(), pin),
            })
            .collect();
        Ok(Some(CommitInput {
            message,
            files,
            source_changed,
            pins,
            changed_paths,
        }))
    }
}

/// Whether either side of a changed Rust file holds tests, and whether its code outside them
/// changed.
fn rust_sides(before: (&str, Option<&str>), after: (&str, Option<&str>)) -> (bool, bool) {
    let read = |(path, text): (&str, Option<&str>)| {
        rust_reader::read(text.unwrap_or_default(), rust_reader::is_test_file(path))
    };
    let (b, a) = (read(before), read(after));
    (b.has_tests() || a.has_tests(), b.product != a.product)
}

/// The command, over the repository of the current directory.
pub fn main(ctx: &mut Ctx<'_>, args: &[String]) -> Result<i32> {
    let value = |name: &str, fallback: &str| match arg_value(args, name) {
        None => fallback.to_owned(),
        Some(v) => v.unwrap_or("undefined").to_owned(),
    };
    // A flag given last leaves no value at all: the original's `undefined`.
    let last = |name: &str| arg_value(args, name) == Some(None);
    let head = value("--head", "HEAD");
    let mut base = value("--base", "origin/main");
    let (cwd, env) = (ctx.cwd.clone(), ctx.env.clone());
    let repo = Repo {
        cwd: &cwd,
        env: &env,
    };
    if last("--base") || !repo.is_commit(&base) {
        let fallback = repo
            .try_git(&["merge-base", &head, "origin/main"])
            .map(|s| sb_js::trim(&s).to_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                repo.try_git(&["rev-parse", &format!("{head}^")])
                    .map(|s| sb_js::trim(&s).to_owned())
            })
            .unwrap_or_else(|| "undefined".to_owned());
        let shown = if base.is_empty() || last("--base") {
            "(none)"
        } else {
            &base
        };
        ctx.log(&format!(
            "check-test-integrity: base {shown} is not a commit here; using {fallback}"
        ));
        base = fallback;
    }
    if args.iter().any(|a| a == "--walk-back-skip-ci") {
        base = repo.walk_back_skipped(base);
    }
    let range = format!("{base}..{head}");
    let shas = repo.git(&["rev-list", "--reverse", "--no-merges", &range])?;
    let shas: Vec<&str> = sb_js::trim(&shas)
        .split('\n')
        .filter(|s| !s.is_empty())
        .collect();
    let (mut failed, mut justified, mut ungoverned, mut governed_count) = (0, 0, 0, 0);
    let mut judged: Vec<(Vec<String>, Option<String>)> = Vec::new();
    for sha in &shas {
        let Some(input) = repo.commit_input(sha)? else {
            continue;
        };
        let verdict = judge_commit(&input);
        judged.push((input.changed_paths.clone(), verdict.justification.clone()));
        let subject = input.message.split('\n').next().unwrap_or_default();
        let short = sb_js::slice16(sha, 0, Some(8));
        if !verdict.findings.is_empty() {
            let list = bullets(&verdict.findings, "");
            if let Some(justification) = &verdict.justification {
                justified += 1;
                ctx.log(&format!(
                    "  {short} {subject}\n{list}\n    justified: {justification}"
                ));
            } else {
                failed += 1;
                ctx.error(&format!("  {short} {subject}\n{list}"));
            }
        }
        if !verdict.governed.is_empty() {
            governed_count += 1;
            let list = bullets(&verdict.governed, "governed file changed: ");
            if let Some(reason) = &verdict.governance_reason {
                ctx.log(&format!(
                    "  {short} {subject}\n{list}\n    explained: {reason}"
                ));
            } else {
                ungoverned += 1;
                ctx.error(&format!("  {short} {subject}\n{list}"));
            }
        }
    }
    // From where the range left main: a base ahead of the fork must not count main's own changes
    // as this range's growth.
    let size_base = repo
        .try_git(&["merge-base", &base, &head])
        .map(|s| sb_js::trim(&s).to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| base.clone());
    let grown: Vec<_> = [size_pin(), rust_size_pin()]
        .iter()
        .flat_map(|size| {
            baseline_growth(
                read_pin(repo.show_at(&size_base, size.file).as_deref(), size).as_ref(),
                |file| repo.show_at(&size_base, file),
                |file| repo.show_at(&head, file),
            )
        })
        .collect();
    let mut unsaid_growth = 0;
    for (file, from, to) in &grown {
        let said = judged
            .iter()
            .find(|(paths, justification)| justification.is_some() && paths.contains(file));
        if let Some((_, Some(justification))) = said {
            ctx.log(&format!(
                "  baselined file grew: {file} {from} -> {to}\n    justified: {justification}"
            ));
        } else {
            unsaid_growth += 1;
            ctx.error(&format!(
                "  baselined file grew: {file} {from} -> {to} (SIZE_BASELINE, docs/contracts/file-size.md)"
            ));
        }
    }
    ctx.log(&format!(
        "check-test-integrity: {} commit(s) checked, {} weakened ({justified} justified), \
         {governed_count} changed a governed file ({} explained), {} baselined file(s) grew ({} justified)",
        shas.len(),
        failed + justified,
        governed_count - ungoverned,
        grown.len(),
        grown.len() - unsaid_growth,
    ));
    let mut code = 0;
    if unsaid_growth > 0 {
        ctx.error(
            "A file in SIZE_BASELINE is longer at the head than at the base, even if it is still under its line.\n\
             Move the new code into a module beside it, or take out as many lines as you add. When it truly\n\
             cannot live elsewhere, a commit in the range that changes the file says why in a line\n  \
             Test-Weakened: <why this code must sit in the big file>\n\
             docs/contracts/file-size.md",
        );
        code = 1;
    }
    if ungoverned > 0 {
        ctx.error(
            "A commit above changes a file that enforces the rules without saying why. Add a line\n  \
             Governance-Change: <what rule changes, and why the old one was wrong or incomplete>\n\
             to that commit's message. docs/contracts/governance.md",
        );
        code = 1;
    }
    if failed > 0 {
        ctx.error(
            "A commit above weakens a test without saying why. Make the code pass the test, or — when the\n\
             test itself was wrong — say so in that commit's message with a line\n  \
             Test-Weakened: <what the old assertion measured, and why that was not the contract>\n\
             (a pushed commit is not amended: revert and recommit, or follow up). docs/contracts/test-integrity.md",
        );
        code = 1;
    }
    Ok(code)
}

fn bullets(lines: &[String], lead: &str) -> String {
    lines
        .iter()
        .map(|l| format!("    - {lead}{l}"))
        .collect::<Vec<_>>()
        .join("\n")
}
